//! 窗口定位、画面抓取、键鼠注入（仅 Win32，无第三方钩子）

use std::ffi::c_void;
use std::ptr;

use windows_sys::Win32::Foundation::{CloseHandle, HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
    GetDC, GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT,
    DIB_RGB_COLORS, DIB_USAGE, HBITMAP, HDC, HGDIOBJ, RGBQUAD, SRCCOPY,
};
use windows_sys::Win32::Storage::Xps::PrintWindow;
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_WHEEL, MOUSEINPUT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetWindowTextLengthW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, PW_RENDERFULLCONTENT, SetCursorPos, SetForegroundWindow, ShowWindow,
    SW_RESTORE,
};

pub const TARGET_EXE: &str = "PetitPlanet.exe";

pub struct GameWindow {
    pub hwnd: HWND,
    pub pid: u32,
    pub exe: String,
    pub title: String,
}

#[derive(Clone, Copy, Debug)]
pub struct ClientBox {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

struct EnumCtx {
    needle: String,
    found: Option<GameWindow>,
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: isize) -> i32 {
    let ctx = &mut *(lparam as *mut EnumCtx);
    if ctx.found.is_some() {
        return 1;
    }
    if IsWindowVisible(hwnd) == 0 {
        return 1;
    }
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == 0 {
        return 1;
    }
    let Some(exe) = process_exe_name(pid) else {
        return 1;
    };
    if !exe.eq_ignore_ascii_case(&ctx.needle) {
        return 1;
    }
    if GetWindowTextLengthW(hwnd) == 0 {
        return 1;
    }
    ctx.found = Some(GameWindow {
        hwnd,
        pid,
        exe,
        title: window_title(hwnd),
    });
    1
}

fn window_title(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let n = windows_sys::Win32::UI::WindowsAndMessaging::GetWindowTextW(
            hwnd,
            buf.as_mut_ptr(),
            len + 1,
        );
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}

fn process_exe_name(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size);
        CloseHandle(handle);
        if ok == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..size as usize]);
        Some(
            full.rsplit(['\\', '/'])
                .next()
                .unwrap_or(&full)
                .to_string(),
        )
    }
}

pub fn find_game() -> Option<GameWindow> {
    let mut ctx = EnumCtx {
        needle: TARGET_EXE.to_string(),
        found: None,
    };
    unsafe {
        EnumWindows(Some(enum_proc), &mut ctx as *mut EnumCtx as isize);
    }
    ctx.found
}

pub fn client_box(hwnd: HWND) -> Option<ClientBox> {
    unsafe {
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetClientRect(hwnd, &mut rc) == 0 {
            return None;
        }
        let mut origin = POINT { x: 0, y: 0 };
        if ClientToScreen(hwnd, &mut origin) == 0 {
            return None;
        }
        Some(ClientBox {
            x: origin.x,
            y: origin.y,
            w: rc.right - rc.left,
            h: rc.bottom - rc.top,
        })
    }
}

pub fn focus(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
    }
}

pub fn foreground_is(hwnd: HWND) -> bool {
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() == hwnd
    }
}

struct FrameBuffer {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
}

impl Drop for FrameBuffer {
    fn drop(&mut self) {
        unsafe {
            if !self.old.is_null() {
                SelectObject(self.dc, self.old);
            }
            if !self.bmp.is_null() {
                DeleteObject(self.bmp as HGDIOBJ);
            }
            if !self.dc.is_null() {
                DeleteDC(self.dc);
            }
        }
    }
}

fn make_buffer(w: i32, h: i32) -> Option<FrameBuffer> {
    unsafe {
        let screen = GetDC(ptr::null_mut());
        if screen.is_null() {
            return None;
        }
        // 位图必须在使用屏幕 DC 之前创建（ReleaseDC 之后该 DC 即失效）
        let dc = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, h);
        ReleaseDC(ptr::null_mut(), screen);
        if dc.is_null() || bmp.is_null() {
            if !bmp.is_null() {
                DeleteObject(bmp as HGDIOBJ);
            }
            if !dc.is_null() {
                DeleteDC(dc);
            }
            return None;
        }
        let old = SelectObject(dc, bmp as HGDIOBJ);
        Some(FrameBuffer { dc, bmp, old })
    }
}

fn read_pixels(buf: &FrameBuffer, w: i32, h: i32) -> Option<Vec<u8>> {
    unsafe {
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB as u32,
                biSizeImage: (w * h * 4) as u32,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [RGBQUAD {
                rgbBlue: 0,
                rgbGreen: 0,
                rgbRed: 0,
                rgbReserved: 0,
            }; 1],
        };
        let mut out = vec![0u8; (w * h * 4) as usize];
        let got = GetDIBits(
            buf.dc,
            buf.bmp,
            0,
            h as u32,
            out.as_mut_ptr() as *mut c_void,
            &mut bi,
            DIB_RGB_COLORS as DIB_USAGE,
        );
        if got == 0 {
            return None;
        }
        // BGRA -> RGBA
        for px in out.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }
        Some(out)
    }
}

/// 抓帧诊断日志（与 cook.rs 写同一文件），排查 GDI 操作崩溃。
fn wlog(msg: &str) {
    use std::io::Write;
    use std::sync::Mutex;
    static WLOG_LOCK: Mutex<()> = Mutex::new(());
    let _g = WLOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let p = std::env::temp_dir().join("prb_scan_trace.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "{}", msg);
        let _ = f.flush();
    }
}

/// 优先 PrintWindow（可抓被遮挡/加速渲染窗口），失败或全黑时退回窗口 DC 位图。
pub fn capture(hwnd: HWND) -> Result<(Vec<u8>, i32, i32), String> {
    let area = client_box(hwnd).ok_or("取窗口客户区失败")?;
    if area.w <= 0 || area.h <= 0 {
        return Err("窗口尺寸异常".into());
    }
    wlog(&format!("    capture: make_buffer {}x{}", area.w, area.h));
    let buf = make_buffer(area.w, area.h).ok_or("创建离屏位图失败")?;

    wlog("    capture: PrintWindow begin");
    let printed = unsafe { PrintWindow(hwnd, buf.dc, PW_RENDERFULLCONTENT) } != 0;
    wlog(&format!("    capture: PrintWindow -> {}", printed));
    if printed {
        wlog("    capture: read_pixels(A) begin");
        if let Some(px) = read_pixels(&buf, area.w, area.h) {
            if !is_black(&px) {
                wlog("    capture: return path A");
                return Ok((px, area.w, area.h));
            }
        }
    }

    wlog("    capture: fallback GetDC/BitBlt begin");
    unsafe {
        let src = GetDC(hwnd);
        if !src.is_null() {
            let ok = BitBlt(
                buf.dc,
                0,
                0,
                area.w,
                area.h,
                src,
                0,
                0,
                SRCCOPY | CAPTUREBLT,
            );
            ReleaseDC(hwnd, src);
            if ok != 0 {
                if let Some(px) = read_pixels(&buf, area.w, area.h) {
                    if !is_black(&px) {
                        return Ok((px, area.w, area.h));
                    }
                }
            }
        }
    }
    Err("抓帧得到全黑画面：请把游戏切到「窗口化 / 无边框」后重试".into())
}

fn is_black(px: &[u8]) -> bool {
    let mut dark = 0usize;
    let total = px.len() / 4;
    let step = (total / 4000).max(1);
    let mut n = 0usize;
    for i in (0..total).step_by(step) {
        let p = &px[i * 4..i * 4 + 3];
        if p[0] < 8 && p[1] < 8 && p[2] < 8 {
            dark += 1;
        }
        n += 1;
    }
    n > 0 && dark * 100 / n > 98
}

fn send_mouse(flags: u32, data: i32, dx: i32, dy: i32) {
    unsafe {
        let mut input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: data as u32,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        SendInput(1, &mut input, std::mem::size_of::<INPUT>() as i32);
    }
}

pub fn move_cursor(x: i32, y: i32) {
    unsafe {
        SetCursorPos(x, y);
    }
}

pub fn wheel(notches: i32) {
    send_mouse(MOUSEEVENTF_WHEEL, notches * 120, 0, 0);
}

pub fn click() {
    send_mouse(MOUSEEVENTF_LEFTDOWN, 0, 0, 0);
    std::thread::sleep(std::time::Duration::from_millis(40));
    send_mouse(MOUSEEVENTF_LEFTUP, 0, 0, 0);
}

pub fn click_at(x: i32, y: i32) {
    move_cursor(x, y);
    std::thread::sleep(std::time::Duration::from_millis(90));
    click();
}

pub fn sleep_ms(ms: u64) {
    std::thread::sleep(std::time::Duration::from_millis(ms));
}

/// 给悬浮提示条用：不进任务栏、不抢焦点、不参与 Alt+Tab。
pub fn make_tool_overlay(hwnd: HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetWindowLongW, GWL_EXSTYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };
    unsafe {
        let cur = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let next = (cur | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) & !windows_sys::Win32::UI::WindowsAndMessaging::WS_EX_APPWINDOW;
        SetWindowLongW(hwnd, GWL_EXSTYLE, next as i32);
    }
}

/// 当前进程是否以管理员身份运行。
/// 提权时 WebView2 的沙箱无法初始化（创建环境会一直挂住），需要额外传 --no-sandbox。
pub fn is_elevated() -> bool {
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token: HANDLE = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut len: u32 = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            &mut elev as *mut _ as *mut c_void,
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        CloseHandle(token);
        ok != 0 && elev.TokenIsElevated != 0
    }
}
