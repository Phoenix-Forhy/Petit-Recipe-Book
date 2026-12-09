#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! 桌面外壳：tao 建窗 + wry(WebView2) 承载界面，IPC 保留与前端约定的命令/事件名。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use image::ImageEncoder;
use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Icon, Window, WindowBuilder};
use wry::{http::Request, WebView, WebViewBuilder, WebViewBuilderExtWindows};

use petit_recipe_book::session;
use petit_recipe_book::theme;
use petit_recipe_book::win as w;

/// IPC 回调里发回主线程的事件
enum UserEvent {
    Invoke { id: u64, cmd: String, args: serde_json::Value },
    Eval { to: To, js: String },
    ScanDone(Result<String, String>),
    CookScanDone(Result<String, String>),
}

#[derive(Clone, Copy, PartialEq)]
enum To {
    Main,
    Both,
}

struct ScanState {
    cancel: Arc<AtomicBool>,
    running: Arc<Mutex<bool>>,
}

/* ------------------------------------------------------------------ *
 * 桥接：前端只认 window.__TAURI__，这里用初始化脚本补一个等价实现
 * ------------------------------------------------------------------ */

const BRIDGE_JS: &str = r#"
(function () {
  if (window.__PRB__) return;
  var seq = 0, pend = {}, ls = {};
  function parse(raw) { try { return JSON.parse(raw); } catch (e) { return raw; } }
  window.__PRB__ = {
    isApp: true,
    _reply: function (id, ok, raw) {
      var p = pend[id];
      if (!p) return;
      delete pend[id];
      if (ok) p.res(parse(raw)); else p.rej(new Error(String(raw)));
    },
    _emit: function (ch, raw) {
      var v = parse(raw), a = ls[ch] || [];
      for (var i = 0; i < a.length; i++) {
        try { a[i]({ event: ch, payload: v }); } catch (e) { console.error(e); }
      }
    },
    invoke: function (cmd, args) {
      return new Promise(function (res, rej) {
        var id = ++seq;
        pend[id] = { res: res, rej: rej };
        window.ipc.postMessage(JSON.stringify({ id: id, cmd: cmd, args: args || {} }));
      });
    },
    listen: function (ch, cb) {
      (ls[ch] = ls[ch] || []).push(cb);
      return Promise.resolve(function () {
        var a = ls[ch] || [], i = a.indexOf(cb);
        if (i >= 0) a.splice(i, 1);
      });
    }
  };
  window.__TAURI__ = { core: { invoke: window.__PRB__.invoke }, event: { listen: window.__PRB__.listen } };
})();
"#;

fn js_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

/// 无条件写固定文件的生命周期日志（排查静默退出），与 cook 的 scan 日志分开。
fn flog(m: &str) {
    use std::io::Write;
    let p = std::env::temp_dir().join("prb_lifecycle.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "{}", m);
        let _ = f.flush();
    }
}

/// 仅当设置了 PRB_TRACE 时打印，便于现场排查。
fn trace(m: &str) {
    if std::env::var_os("PRB_TRACE").is_none() {
        return;
    }
    eprintln!("[trace] {m}");
    if let Some(p) = std::env::var_os("PRB_TRACE_FILE") {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            let _ = writeln!(f, "{m}");
        }
    }
}

fn eval_reply(proxy: &EventLoopProxy<UserEvent>, id: u64, r: Result<serde_json::Value, String>) {
    let js = match r {
        Ok(v) => format!(
            "window.__PRB__&&window.__PRB__._reply({id},true,{});",
            js_str(&v.to_string())
        ),
        Err(e) => format!(
            "window.__PRB__&&window.__PRB__._reply({id},false,{});",
            js_str(&e)
        ),
    };
    let _ = proxy.send_event(UserEvent::Eval { to: To::Main, js });
}

fn eval_emit(proxy: &EventLoopProxy<UserEvent>, to: To, ch: &str, payload: &str) {
    let js = format!(
        "window.__PRB__&&window.__PRB__._emit({},{});",
        js_str(ch),
        payload
    );
    let _ = proxy.send_event(UserEvent::Eval { to, js });
}

/* ------------------------------------------------------------------ *
 * 路径
 * ------------------------------------------------------------------ */

fn web_dir() -> PathBuf {
    petit_recipe_book::data::web_root()
}

fn data_dir() -> PathBuf {
    let base = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    let dir = base.join("PetitRecipeBook");
    let _ = std::fs::create_dir_all(&dir);
    dir
}


/* ------------------------------------------------------------------ *
 * 本地静态服务：避免 file:// 下 IPC 来源 URI 解析失败（wry 会 panic），
 * 同时让页面可以正常用 fetch / localStorage 之外的常规能力。
 * ------------------------------------------------------------------ */

fn serve(web_root: PathBuf) -> std::io::Result<u16> {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    // 端口固定（失败才顺延）：localStorage 按 origin 隔离，端口一变旧数据就读不到了
    let mut listener = None;
    for port in 39187u16..39197 {
        if let Ok(l) = TcpListener::bind(("127.0.0.1", port)) {
            listener = Some(l);
            break;
        }
    }
    let listener = match listener {
        Some(l) => l,
        None => TcpListener::bind("127.0.0.1:0")?,
    };
    let port = listener.local_addr()?.port();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut s) = conn else { continue };
            let mut buf = [0u8; 8192];
            let n = s.read(&mut buf).unwrap_or(0);
            if n == 0 {
                continue;
            }
            let req = String::from_utf8_lossy(&buf[..n]);
            let mut it = req.split_whitespace();
            let _method = it.next().unwrap_or("GET");
            let raw_path = it.next().unwrap_or("/");

            let mut path = raw_path.split('?').next().unwrap_or("/").to_string();
            // 百分号解码
            let decoded = {
                let b = path.as_bytes();
                let mut out = Vec::with_capacity(b.len());
                let mut i = 0;
                while i < b.len() {
                    if b[i] == b'%' && i + 2 < b.len() {
                        if let Ok(v) = u8::from_str_radix(&path[i + 1..i + 3], 16) {
                            out.push(v);
                            i += 3;
                            continue;
                        }
                    }
                    out.push(b[i]);
                    i += 1;
                }
                String::from_utf8_lossy(&out).to_string()
            };
            path = decoded;

            if path == "/" {
                path = "/index.html".into();
            }
            let rel = path.trim_start_matches('/');
            if rel.contains("..") {
                let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
                continue;
            }
            let file = web_root.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            let body = std::fs::read(&file).unwrap_or_default();
            let status = if body.is_empty() && !file.exists() {
                "404 Not Found"
            } else {
                "200 OK"
            };
            let mime = match file
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str()
            {
                "html" | "htm" => "text/html; charset=utf-8",
                "js" | "mjs" => "text/javascript; charset=utf-8",
                "css" => "text/css; charset=utf-8",
                "json" => "application/json; charset=utf-8",
                "png" => "image/png",
                "jpg" | "jpeg" => "image/jpeg",
                "svg" => "image/svg+xml",
                "ico" => "image/x-icon",
                "woff2" => "font/woff2",
                _ => "application/octet-stream",
            };
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(&body);
        }
    });
    Ok(port)
}

/* ------------------------------------------------------------------ *
 * 命令实现
 * ------------------------------------------------------------------ */

fn probe_game() -> serde_json::Value {
    match w::find_game() {
        Some(g) => {
            let (width, height) = w::client_box(g.hwnd).map(|b| (b.w, b.h)).unwrap_or((0, 0));
            serde_json::json!({
                "found": true, "title": g.title, "exe": g.exe,
                "width": width, "height": height, "message": "已找到游戏窗口"
            })
        }
        None => serde_json::json!({
            "found": false, "title": "", "exe": "", "width": 0, "height": 0,
            "message": "没有找到 PetitPlanet.exe，请先打开游戏"
        }),
    }
}

fn preview_frame() -> serde_json::Value {
    let Some(g) = w::find_game() else {
        return serde_json::json!({"ok": false, "data": "", "width": 0, "height": 0, "message": "没有找到 PetitPlanet.exe"});
    };
    match w::capture(g.hwnd) {
        Ok((px, width, height)) => {
            let mut png = Vec::new();
            match image::codecs::png::PngEncoder::new(&mut png).write_image(
                &px,
                width as u32,
                height as u32,
                image::ExtendedColorType::Rgba8,
            ) {
                Ok(_) => serde_json::json!({
                    "ok": true,
                    "data": format!("data:image/png;base64,{}", b64(&png)),
                    "width": width, "height": height, "message": "抓帧成功"
                }),
                Err(e) => serde_json::json!({
                    "ok": false, "data": "", "width": width, "height": height,
                    "message": format!("编码失败: {e}")
                }),
            }
        }
        Err(e) => {
            serde_json::json!({"ok": false, "data": "", "width": 0, "height": 0, "message": e})
        }
    }
}

fn b64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len() * 4 / 3 + 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/* ------------------------------------------------------------------ *
 * 主流程
 * ------------------------------------------------------------------ */

fn main() {
    // panic hook：把任何 Rust panic（越界/unwrap/线程 panic）写到固定文件，崩溃现场可追。
    std::panic::set_hook(Box::new(|info| {
        use std::io::Write;
        let p = std::env::temp_dir().join("prb_panic.log");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&p)
        {
            let _ = writeln!(f, "=== PANIC at {:?} ===", std::time::SystemTime::now());
            let _ = writeln!(f, "{info}");
        }
    }));
    trace("main: start");
    if std::env::args().any(|a| a == "--selftest") {
        selftest();
        return;
    }
    if std::env::args().any(|a| a == "--thread-selftest") {
        // 在 std::thread::spawn 后台线程里跑短命 OCR，复现真实 worker 线程环境。
        let log = std::env::temp_dir().join("prb_thread_selftest.log");
        let path = std::env::temp_dir().join("prb_wname_1.png");
        let h = std::thread::spawn(move || {
            let mut msg = String::new();
            match petit_recipe_book::ocr::Ocr::recognize_once(std::path::Path::new(&path)) {
                Ok(lines) => {
                    msg.push_str(&format!("OK lines={}\n", lines.len()));
                    for l in &lines { msg.push_str(&format!("  {}\n", l.text)); }
                }
                Err(e) => msg.push_str(&format!("FAILED: {e}\n")),
            }
            let _ = std::fs::write(&log, &msg);
        });
        let _ = h.join();
        return;
    }
    if std::env::args().any(|a| a == "--spawn-selftest") {
        // 模拟真实场景：windows 子系统进程（本 exe）spawn 一个 OCR 短命进程。
        // 对比 --ocr-selftest（从 bash 启动）定位 GUI 子进程环境差异。
        let log = std::env::temp_dir().join("prb_spawn_selftest.log");
        let mut msg = String::new();
        let exe = std::env::current_exe().unwrap_or_default();
        msg.push_str(&format!("exe={}\n", exe.display()));
        let mut cmd = std::process::Command::new(&exe);
        cmd.arg("--ocr-selftest")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        match cmd.output() {
            Ok(o) => {
                msg.push_str(&format!("status={} stdout={:?} stderr={:?}\n",
                    o.status,
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)));
            }
            Err(e) => msg.push_str(&format!("spawn FAILED: {e}\n")),
        }
        let inner = std::env::temp_dir().join("prb_ocr_selftest.log");
        msg.push_str(&format!("inner log exists={}\n", inner.exists()));
        if let Ok(s) = std::fs::read_to_string(&inner) {
            msg.push_str(&format!("inner log:\n{s}\n"));
        }
        let _ = std::fs::write(&log, &msg);
        return;
    }
    if std::env::args().any(|a| a == "--ocr-selftest") {
        // 用 GUI exe 本体（windows 子系统、无控制台）验证短命 OCR 进程是否可用。
        // 结果写固定文件，避免无控制台看不到输出。
        let log = std::env::temp_dir().join("prb_ocr_selftest.log");
        let mut msg = String::new();
        let path = std::env::temp_dir().join("prb_wname_1.png");
        match petit_recipe_book::ocr::Ocr::recognize_once(std::path::Path::new(&path)) {
            Ok(lines) => {
                msg.push_str(&format!("OK lines={}\n", lines.len()));
                for l in &lines {
                    msg.push_str(&format!("  [{}] {}\n", l.text, l.text));
                }
            }
            Err(e) => msg.push_str(&format!("FAILED: {e}\n")),
        }
        let _ = std::fs::write(&log, &msg);
        return;
    }
    if std::env::var_os("PRB_EARLY_EXIT").is_some() {
        eprintln!("[trace] early exit ok");
        return;
    }
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    trace("main: event loop built");
    let proxy = Arc::new(event_loop.create_proxy());

    let scan = Arc::new(ScanState {
        cancel: Arc::new(AtomicBool::new(false)),
        running: Arc::new(Mutex::new(false)),
    });

    let mut main_win: Option<Window> = None;
    let mut overlay_win: Option<Window> = None;
    let mut main_wv: Option<WebView> = None;
    let mut overlay_wv: Option<WebView> = None;

    let root = web_dir();
    trace(&format!("main: web root = {}", root.display()));
    let port = match serve(root) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("启动本地静态服务失败: {e}");
            return;
        }
    };
    trace(&format!("main: serving on 127.0.0.1:{port}"));
    let index = format!("http://127.0.0.1:{port}/index.html");
    let overlay_html = format!("http://127.0.0.1:{port}/overlay.html");

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;
        if std::env::var("PRB_TRACE").is_ok() {
            eprintln!("[trace] event {:?}", std::mem::discriminant(&event));
        }

        match event {
            Event::NewEvents(StartCause::Init) => {
                trace("init: build_main");
                let elevated = w::is_elevated();
                trace(&format!("init: elevated={elevated}"));
                let (win, wv) = build_main(target, &proxy, &index, elevated);
                let main_id = win.id();
                flog(&format!("init: main_win id={:?}", main_id));
                main_wv = Some(wv);
                // 窗口显示后延迟重设 DWM 属性：部分属性（CAPTION_COLOR/Mica）在
                // 窗口尚未映射时设置会不生效，延迟一帧可确保标题栏配色正确。
                if let Some(h) = theme::hwnd_raw(&win) {
                    let dark = theme::system_is_dark();
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(400));
                        theme::setup_raw(h, dark);
                    });
                }
                main_win = Some(win);
                trace("init: build_overlay");
                let (ow, owv) = build_overlay(target, &proxy, &overlay_html, elevated);
                let overlay_id = ow.id();
                flog(&format!("init: overlay_win id={:?}", overlay_id));
                trace("init: done");

                // 调试用：自动切到「图鉴」页并触发一次抓帧预览，验证 IPC 往返
                if std::env::var_os("PRB_SELFTEST_UI").is_some() {
                    let p = proxy.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(1800));
                        let js = r#"
                          (function(){
                            var n = document.querySelector('[data-view="codex"]');
                            if (n) n.click();
                            setTimeout(function(){
                              var b = document.getElementById('scan-preview');
                              if (b) b.click();
                            }, 500);
                          })();
                        "#;
                        let _ = p.send_event(UserEvent::Eval {
                            to: To::Main,
                            js: js.to_string(),
                        });
                    });
                }
                overlay_wv = Some(owv);
                overlay_win = Some(ow);
            }

            Event::UserEvent(UserEvent::Eval { to, js }) => {
                if let Some(wv) = &main_wv {
                    let _ = wv.evaluate_script(&js);
                }
                if to == To::Both {
                    if let Some(wv) = &overlay_wv {
                        let _ = wv.evaluate_script(&js);
                    }
                }
            }

            Event::UserEvent(UserEvent::Invoke { id, cmd, args }) => {
                let proxy = proxy.clone();
                match cmd.as_str() {
                    "probe_game" => eval_reply(&proxy, id, Ok(probe_game())),
                    "get_theme" => {
                        // 返回系统当前是否深色，供前端「跟随系统」判定
                        eval_reply(&proxy, id, Ok(serde_json::json!(theme::system_is_dark())));
                    }
                    "set_theme" => {
                        // mode: system / light / dark；同步标题栏明暗
                        let mode = args.get("mode").and_then(|v| v.as_str()).unwrap_or("system");
                        let dark = match mode {
                            "dark" => true,
                            "light" => false,
                            _ => theme::system_is_dark(),
                        };
                        if let Some(win) = &main_win {
                            theme::set_dark(win, dark);
                        }
                        eval_reply(&proxy, id, Ok(serde_json::json!(true)));
                    }
                    "cancel_scan" => {
                        scan.cancel.store(true, Ordering::Relaxed);
                        eval_reply(&proxy, id, Ok(serde_json::json!(true)));
                    }
                    // ---- 导出文件到用户设置目录（替代 WebView2 下载弹窗） ----
                    "get_export_dir" => {
                        let d = petit_recipe_book::export::export_dir();
                        eval_reply(&proxy, id, Ok(serde_json::json!(d.to_string_lossy().to_string())));
                    }
                    "set_export_dir" => {
                        let dir = args.get("dir").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let proxy2 = proxy.clone();
                        std::thread::spawn(move || {
                            let r = petit_recipe_book::export::set_export_dir(&dir)
                                .map(|d| serde_json::json!(d))
                                .map_err(|e| e);
                            eval_reply(&proxy2, id, r);
                        });
                    }
                    "pick_export_dir" => {
                        let proxy2 = proxy.clone();
                        std::thread::spawn(move || {
                            let r = petit_recipe_book::export::pick_dir()
                                .map(|opt| serde_json::json!(opt))
                                .map_err(|e| e);
                            eval_reply(&proxy2, id, r);
                        });
                    }
                    "save_export" => {
                        let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("export.txt").to_string();
                        let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let proxy2 = proxy.clone();
                        std::thread::spawn(move || {
                            let r = petit_recipe_book::export::save_file(&name, &content)
                                .map(|p| serde_json::json!(p))
                                .map_err(|e| e);
                            eval_reply(&proxy2, id, r);
                        });
                    }
                    "open_export_dir" => {
                        let r = petit_recipe_book::export::open_export_dir()
                            .map(|_| serde_json::json!(true))
                            .map_err(|e| e);
                        eval_reply(&proxy, id, r);
                    }
                    "load_state" => {
                        let p = data_dir().join("state.json");
                        let body = std::fs::read_to_string(&p).unwrap_or_else(|_| "{}".into());
                        eval_reply(&proxy, id, Ok(serde_json::Value::String(body)));
                    }
                    "save_state" => {
                        let p = data_dir().join("state.json");
                        let body = args
                            .get("json")
                            .and_then(|v| v.as_str())
                            .unwrap_or("{}")
                            .to_string();
                        eval_reply(&proxy, id, std::fs::write(p, body).map(|_| serde_json::json!(null)).map_err(|e| e.to_string()));
                    }
                    "save_diag" => {
                        let body = args
                            .get("payload")
                            .and_then(|v| v.as_str())
                            .unwrap_or("{}")
                            .to_string();
                        let proxy2 = proxy.clone();
                        std::thread::spawn(move || {
                            let dir = data_dir().join("diag");
                            let r = std::fs::create_dir_all(&dir)
                                .and_then(|_| {
                                    let stamp = std::time::SystemTime::now()
                                        .duration_since(std::time::UNIX_EPOCH)
                                        .map(|d| d.as_secs())
                                        .unwrap_or(0);
                                    std::fs::write(dir.join(format!("scan-{stamp}.json")), body)
                                })
                                .map(|_| serde_json::json!(dir.display().to_string()))
                                .map_err(|e| e.to_string());
                            eval_reply(&proxy2, id, r);
                        });
                    }
                    "preview_frame" => {
                        let proxy2 = proxy.clone();
                        std::thread::spawn(move || {
                            eval_reply(&proxy2, id, Ok(preview_frame()));
                        });
                    }
                    "start_scan" => {
                        let already = {
                            let mut running = scan.running.lock().unwrap();
                            let busy = *running;
                            if !busy {
                                *running = true;
                            }
                            busy
                        };
                        if already {
                            eval_reply(&proxy, id, Err("已经在扫描了".into()));
                        } else {
                        scan.cancel.store(false, Ordering::Relaxed);

                        // 让出前台：隐藏主窗 → 亮出悬浮条 → 再抓游戏
                        if let Some(win) = &main_win {
                            win.set_visible(false);
                        }
                        if let Some(win) = &overlay_win {
                            if let Some(mon) = target.primary_monitor() {
                                let size = mon.size();
                                let scale = mon.scale_factor() as f64;
                                let x = size.width as f64 / scale - 320.0;
                                win.set_outer_position(PhysicalPosition::new(x as i32, 24));
                            }
                            win.set_visible(true);
                            win.set_always_on_top(true);
                        }
                        eval_reply(&proxy, id, Ok(serde_json::json!(null)));

                        let proxy3 = proxy.clone();
                        let cancel = scan.cancel.clone();
                        let running2 = scan.running.clone();
                        std::thread::spawn(move || {
                            eval_emit(
                                &proxy3,
                                To::Both,
                                "scan://progress",
                                &serde_json::to_string(&session::Progress {
                                    stage: "准备中",
                                    frame: 0,
                                    cells: 0,
                                    groups: 0,
                                    note: "请勿切换窗口".into(),
                                })
                                .unwrap_or_else(|_| "{}".into()),
                            );
                            std::thread::sleep(std::time::Duration::from_millis(150));

                            let cb = |p: session::Progress| {
                                if let Ok(s) = serde_json::to_string(&p) {
                                    eval_emit(&proxy3, To::Both, "scan://progress", &s);
                                }
                            };
                            let result = session::run(cb, cancel);
                            *running2.lock().unwrap() = false;
                            let payload = match &result {
                                Ok(out) => serde_json::to_string(out).map_err(|e| e.to_string()),
                                Err(e) => Err(e.clone()),
                            };
                            let _ = proxy3.send_event(UserEvent::ScanDone(payload));
                        });
                        }
                    }
                    "start_cook_scan" => {
                        flog("CMD start_cook_scan received");
                        // 烹饪选择界面扫描：只找「待掌握」菜名，语义与旧图鉴扫描不同。
                        let already = {
                            let mut running = scan.running.lock().unwrap();
                            let busy = *running;
                            if !busy { *running = true; }
                            busy
                        };
                        if already {
                            eval_reply(&proxy, id, Err("已经在扫描了".into()));
                        } else {
                            scan.cancel.store(false, Ordering::Relaxed);
                            // 让出前台：隐藏主窗 → 亮出悬浮条 → 再抓游戏
                            if let Some(win) = &main_win { win.set_visible(false); }
                            if let Some(win) = &overlay_win {
                                if let Some(mon) = target.primary_monitor() {
                                    let size = mon.size();
                                    let scale = mon.scale_factor() as f64;
                                    let x = size.width as f64 / scale - 320.0;
                                    win.set_outer_position(PhysicalPosition::new(x as i32, 24));
                                }
                                win.set_visible(true);
                                win.set_always_on_top(true);
                            }
                            eval_reply(&proxy, id, Ok(serde_json::json!(null)));

                            let proxy3 = proxy.clone();
                            let cancel = scan.cancel.clone();
                            let running2 = scan.running.clone();
                            std::thread::spawn(move || {
                                let cb = |p: session::Progress| {
                                    if let Ok(s) = serde_json::to_string(&p) {
                                        eval_emit(&proxy3, To::Both, "cook://progress", &s);
                                    }
                                };
                                let result = petit_recipe_book::cook::run(cb, cancel);
                                flog(&format!("cook::run returned ok={}", result.is_ok()));
                                *running2.lock().unwrap() = false;
                                let payload = match &result {
                                    Ok(out) => serde_json::to_string(out).map_err(|e| e.to_string()),
                                    Err(e) => Err(e.clone()),
                                };
                                let _ = proxy3.send_event(UserEvent::CookScanDone(payload));
                            });
                        }
                    }
                    other => {
                        eval_reply(&proxy, id, Err(format!("未知命令: {other}")));
                    }
                }
            }

            Event::UserEvent(UserEvent::ScanDone(payload)) => {
                if let Some(win) = &overlay_win {
                    win.set_visible(false);
                }
                if let Some(win) = &main_win {
                    win.set_visible(true);
                    win.set_focus();
                }
                match payload {
                    Ok(json) => eval_emit(&proxy, To::Main, "scan://done", &json),
                    Err(e) => eval_emit(
                        &proxy,
                        To::Main,
                        "scan://error",
                        &js_str(&e),
                    ),
                }
            }

            Event::UserEvent(UserEvent::CookScanDone(payload)) => {
                if let Some(win) = &overlay_win {
                    win.set_visible(false);
                }
                if let Some(win) = &main_win {
                    win.set_visible(true);
                    win.set_focus();
                }
                match payload {
                    Ok(json) => eval_emit(&proxy, To::Main, "cook://done", &json),
                    Err(e) => eval_emit(&proxy, To::Main, "cook://error", &js_str(&e)),
                }
            }

            Event::WindowEvent { window_id, event, .. } => match event {
                WindowEvent::CloseRequested => {
                    let main_id = main_win.as_ref().map(|w| w.id());
                    let overlay_id = overlay_win.as_ref().map(|w| w.id());
                    let which = if Some(window_id) == main_id {
                        "MAIN"
                    } else if Some(window_id) == overlay_id {
                        "OVERLAY"
                    } else {
                        "UNKNOWN"
                    };
                    flog(&format!(
                        "CloseRequested from {which} (wid={:?}, scanning={}) -> EXIT",
                        window_id,
                        scan.running.lock().map(|r| *r).unwrap_or(false)
                    ));
                    *control_flow = ControlFlow::Exit;
                }
                _ => {}
            },

            Event::LoopDestroyed => {
                flog("LoopDestroyed: event loop exiting");
            }
            _ => {}
        }
    });
}

/* ------------------------------------------------------------------ *
 * 自检：不弹界面，验证「找窗口 → 抓帧 → OCR」整条链路
 * ------------------------------------------------------------------ */

fn selftest() {
    let out = |s: &str| {
        println!("{s}");
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(std::env::temp_dir().join("prb-selftest.log"))
        {
            let _ = writeln!(f, "{s}");
        }
    };
    out(&format!("web_dir = {}", web_dir().display()));
    out(&format!("elevated = {}", w::is_elevated()));
    match w::find_game() {
        Some(g) => {
            out(&format!("找到游戏: {} | pid={} | 标题={}", g.exe, g.pid, g.title));
            match w::client_box(g.hwnd) {
                Some(b) => out(&format!("客户区 {}x{} @ ({},{})", b.w, b.h, b.x, b.y)),
                None => out("取客户区失败"),
            }
            match w::capture(g.hwnd) {
                Ok((px, cw, ch)) => {
                    out(&format!("抓帧成功 {cw}x{ch}"));
                    let png = data_dir().join("selftest.png");
                    let mut buf = Vec::new();
                    if image::codecs::png::PngEncoder::new(&mut buf)
                        .write_image(&px, cw as u32, ch as u32, image::ExtendedColorType::Rgba8)
                        .is_ok()
                    {
                        let _ = std::fs::write(&png, &buf);
                        out(&format!("截图已存 {}", png.display()));
                    }
                    let t0 = std::time::Instant::now();
                    match petit_recipe_book::ocr::Ocr::spawn() {
                        Ok(mut ocr) => match ocr.recognize(&png) {
                            Ok(lines) => {
                                out(&format!("OCR {} 行，耗时 {:?}", lines.len(), t0.elapsed()));
                                for l in lines.iter().take(14) {
                                    out(&format!("  ({},{}) {}", l.x, l.y, l.text));
                                }
                                // 顺便跑一遍版面解析，直接告诉用户"对齐没对齐"
                                let a = petit_recipe_book::vision::analyze(&px, cw, ch, &lines, None);
                                out(&format!(
                                    "版面：{} 组 / {} 格 · 拟合列距 {:.1} 行距 {:.1} 列数 {} （{} 维）· 顶部计数 {:?}",
                                    a.groups.len(),
                                    a.cells.len(),
                                    a.geom.col_pitch,
                                    a.geom.row_pitch,
                                    a.geom.cols,
                                    a.geom.fits,
                                    a.top
                                ));
                                if a.groups.is_empty() {
                                    out("  ⚠ 没识别到分组标题（如「炒菜 4/9」），请确认停在万象收藏→菜肴→网格视图");
                                }
                                for g in a.groups.iter().take(6) {
                                    let n = a.cells.iter().filter(|c| c.group == g.name).count();
                                    out(&format!(
                                        "  组 {} {}/{} header_y={:.0} 本帧 {} 格",
                                        g.name, g.unlocked, g.total, g.header_y, n
                                    ));
                                }
                                if let Some(n) = &a.geom_note {
                                    out(&format!("  注意：{n}"));
                                }
                                let mut sample: Vec<_> = a.cells.iter().take(10).collect();
                                sample.sort_by_key(|c| (c.group.clone(), c.row, c.col));
                                for c in sample {
                                    out(&format!(
                                        "   {} r{}c{} y={:.0} sat={:.2} {}",
                                        c.group,
                                        c.row,
                                        c.col,
                                        c.y,
                                        c.sat,
                                        c.name.clone().unwrap_or_else(|| "?".into())
                                    ));
                                }
                            }
                            Err(e) => out(&format!("OCR 失败: {e}")),
                        },
                        Err(e) => out(&format!("OCR 启动失败: {e}")),
                    }
                }
                Err(e) => out(&format!("抓帧失败: {e}")),
            }
        }
        None => out("没找到 PetitPlanet.exe"),
    }
}

/// 应用图标：预生成的 256×256 RGBA（来自 icons/icon.ico），设到标题栏/任务栏，
/// 避免用系统默认的「无图标窗口」观感。解码失败时静默回退到默认图标。
fn app_icon() -> Option<Icon> {
    const RGBA: &[u8] = include_bytes!("../assets/icon.rgba");
    Icon::from_rgba(RGBA.to_vec(), 256, 256).ok()
}

fn build_main(
    target: &EventLoopWindowTarget<UserEvent>,
    proxy: &Arc<EventLoopProxy<UserEvent>>,
    index: &str,
    elevated: bool,
) -> (Window, WebView) {
    let mut wb = WindowBuilder::new()
        .with_title("星布谷地 · 菜谱手册")
        .with_inner_size(LogicalSize::new(1320.0, 880.0))
        .with_min_inner_size(LogicalSize::new(1024.0, 640.0))
        .with_window_icon(app_icon());
    if std::env::var_os("PRB_SELFTEST_UI").is_some() {
        // 自检时置顶，避免被全屏游戏盖住导致截图看不到界面
        wb = wb.with_always_on_top(true);
    }
    let win = wb.build(target).expect("创建主窗口失败");
    // DWM 美化：圆角 + Mica + 标题栏跟随系统明暗（best-effort，Win10 自动降级）
    theme::setup(&win);

    let p = proxy.clone();
    let mut b = WebViewBuilder::new(&win)
        .with_url(index)
        .with_initialization_script(BRIDGE_JS)
        .with_devtools(cfg!(debug_assertions))
        .with_ipc_handler(move |req: Request<String>| {
            handle_ipc(req, &p);
        });
    if elevated {
        // 提权运行时 WebView2 沙箱无法初始化，创建环境会挂死
        b = b.with_additional_browser_args("--no-sandbox");
    }
    let wv = b.build().expect("创建 WebView 失败");
    (win, wv)
}

fn build_overlay(
    target: &EventLoopWindowTarget<UserEvent>,
    proxy: &Arc<EventLoopProxy<UserEvent>>,
    html: &str,
    elevated: bool,
) -> (Window, WebView) {
    let win = WindowBuilder::new()
        .with_title("prb-overlay")
        .with_inner_size(LogicalSize::new(300.0, 72.0))
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(false)
        .with_always_on_top(true)
        .with_visible(false)
        .build(target)
        .expect("创建悬浮窗失败");

    {
        use tao::platform::windows::WindowExtWindows;
        w::make_tool_overlay(win.hwnd() as _);
        let _ = win.set_ignore_cursor_events(true);
    }

    let p = proxy.clone();
    let mut b = WebViewBuilder::new(&win)
        .with_url(html)
        .with_transparent(true)
        .with_background_color((0, 0, 0, 0))
        .with_initialization_script(BRIDGE_JS)
        .with_ipc_handler(move |req: Request<String>| {
            handle_ipc(req, &p);
        });
    if elevated {
        b = b.with_additional_browser_args("--no-sandbox");
    }
    let wv = b.build().expect("创建悬浮 WebView 失败");
    (win, wv)
}

fn handle_ipc(req: Request<String>, proxy: &Arc<EventLoopProxy<UserEvent>>) {
    let body = req.body();
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else {
        return;
    };
    let id = v.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
    let cmd = v
        .get("cmd")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let args = v.get("args").cloned().unwrap_or(serde_json::json!({}));
    let _ = proxy.send_event(UserEvent::Invoke { id, cmd, args });
}
