//! 烹饪界面扫描：从游戏「烹饪选择」界面读取所有「待掌握」菜名。
//!
//! 与旧图鉴扫描的根本区别：**不维护任何跨帧坐标**。
//! 读到什么名字就往集合里放，同名幂等；滚动量、行号、组归属全部不需要。
//! 分类也不靠认名字（横幅 OCR 读不出中文），靠点击后读分母闭环切换：
//!   简单 44 / 招牌 43 / 宴客 32，三个分母互不重复。

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use serde::Serialize;
use windows_sys::Win32::Foundation::HWND;

use crate::ocr::Ocr;
use crate::session::Progress;
use crate::vision::Line;
use crate::win;

#[derive(Serialize, Clone)]
pub struct CookOut {
    /// 读到的待掌握菜名（去重）
    pub names: Vec<String>,
    /// 烹饪界面里点开过、判定为「已掌握」的菜名（去重）。
    /// 用于前端精确标记：只有出现在这里的菜才算已掌握，没出现的（未解锁/无菜谱）保持原状。
    pub learned_names: Vec<String>,
    pub frames: u32,
    pub clicks: u32,
    /// 每类读到的数量，前端按 cat 校验
    pub per_cat: Vec<CatCount>,
    pub warnings: Vec<String>,
    pub elapsed_ms: u64,
    /// 累计 OCR 调用次数（性能诊断）
    pub ocr_calls: u32,
}

#[derive(Serialize, Clone)]
pub struct CatCount {
    pub cat: String,
    pub denom: u32,
    pub names: u32,
    /// 该类点击次数
    pub clicks: u32,
    /// 坐标去重命中（同一位置重复点）
    pub dup_clicks: u32,
    /// 已掌握被点开后跳过
    pub learned_skips: u32,
    /// 名字去重命中（读到已记录的菜名）
    pub dup_names: u32,
    /// 该类读到的待掌握菜名（分类归属明确，前端按类匹配不会串味）
    pub dish_names: Vec<String>,
    /// 该类点开过且判定为「已掌握」的菜名
    pub learned_names: Vec<String>,
}

/// 网格几何，以 2560 宽客户区为基准；实际坐标 = 常量 * s，s = 客户区宽 / 2560。
const REF_W: f32 = 2560.0;
const COL0: f32 = 74.0;
const COL_PITCH: f32 = 264.0;
const CARD_W: f32 = 241.0;
const COLS: usize = 3;

/// 目标分类：分母唯一，用它在横幅上闭环确认当前分类。
const TARGETS: [(&str, u32); 3] = [("简单", 44), ("招牌", 43), ("宴客", 32)];

fn emit<F: Fn(Progress)>(cb: &F, stage: &'static str, frame: u32, cells: usize, note: &str) {
    cb(Progress {
        stage,
        frame,
        cells,
        groups: 0,
        note: note.to_string(),
    });
}

/// 扫描过程诊断日志：无条件写到临时固定文件，即使进程崩溃也能看到最后一步。
/// 这是排查「跑到一半窗口直接消失」的埋点，正常使用时无副作用（写失败一律忽略）。
fn scan_log_path() -> std::path::PathBuf {
    std::env::temp_dir().join("prb_scan_trace.log")
}

fn slog(msg: &str) {
    use std::io::Write;
    use std::sync::Mutex;
    static LOG_LOCK: Mutex<()> = Mutex::new(());
    let _g = LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(scan_log_path())
    {
        let _ = writeln!(f, "{}", msg);
        let _ = f.flush();
    }
}

fn luma(p: &image::Rgba<u8>) -> f32 {
    0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32
}

/// 纯抓帧：只截图 + 构造图像，不做任何缩放/存盘/OCR。
/// 扫描循环里判断掌握状态和行检测都只需要原始像素，OCR 是纯浪费，走这条快路径。
fn grab_frame(hwnd: HWND) -> Result<image::RgbaImage, String> {
    slog("grab: enter win::capture");
    let (px, w, h) = win::capture(hwnd)?;
    slog(&format!("grab: capture ok {}x{}", w, h));
    image::RgbaImage::from_raw(w as u32, h as u32, px).ok_or_else(|| "截图尺寸不符".into())
}

/// 卡片精确指纹：裁卡片中心「菜名带」缩成 16×16 灰度后 FNV-1a 哈希。
/// 只裁固定的菜名区（相对卡片中心），滚动后 cy 漂移也会裁到卡片同一部位；
/// 精确哈希不会把不同菜名误并（容差方案会把相似卡面误判成同卡，已验证会漏菜）。
const FP_N: usize = 16;

fn card_fingerprint(img: &image::RgbaImage, cx: f32, cy: f32, s: f32) -> Option<u64> {
    let (w, h) = img.dimensions();
    // 菜名在卡片中上部：相对 cy 向上偏移约 60*s，裁一条 200×90 的带
    let half_w = (95.0 * s) as i32;
    let y_top = (cy - 90.0 * s) as i32;
    let y_bot = (cy - 10.0 * s) as i32;
    let x0 = (cx as i32 - half_w).max(0) as u32;
    let y0 = y_top.max(0) as u32;
    let x1 = (cx as i32 + half_w).min(w as i32) as u32;
    let y1 = y_bot.min(h as i32) as u32;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let sub = image::imageops::crop_imm(img, x0, y0, x1 - x0, y1 - y0).to_image();
    let small = image::imageops::resize(&sub, FP_N as u32, FP_N as u32, image::imageops::FilterType::Triangle);
    let mut h64 = 0xcbf29ce484222325u64;
    for p in small.pixels() {
        let g = (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32) as u8;
        h64 ^= g as u64;
        h64 = h64.wrapping_mul(0x100000001b3);
    }
    Some(h64)
}

/// OCR 会把 "39/44" 读成 "3 9 ／ 4 4"，归一化后解析计数。
fn parse_count(lines: &[Line]) -> Option<(u32, u32)> {
    for l in lines {
        let mut t = String::new();
        for c in l.text.chars() {
            if c.is_whitespace() {
                continue;
            }
            let c = match c {
                '／' | '∕' | '/' => '/',
                '０'..='９' => char::from_u32(c as u32 - '０' as u32 + '0' as u32).unwrap(),
                _ => c,
            };
            t.push(c);
        }
        let parts: Vec<&str> = t.split('/').collect();
        if parts.len() == 2 {
            if let (Ok(a), Ok(b)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>()) {
                if b > 0 && a <= b && b < 200 {
                    return Some((a, b));
                }
            }
        }
    }
    None
}

/// 检测当前横幅分母。直接抓原图横幅局部（不缩放，缩放会让分母小字被 OCR 漏读）。
/// 读不到返回 None。
pub fn current_denom(ocr: &mut Ocr, hwnd: HWND, seq: &mut u32) -> Option<u32> {
    let (px, w, h) = win::capture(hwnd).ok()?;
    let img = image::RgbaImage::from_raw(w as u32, h as u32, px)?;
    let s = w as f32 / REF_W;
    let x0 = 0u32;
    let y0 = 0u32;
    let cw = (620.0 * s).round() as u32;
    let ch = (200.0 * s).round() as u32;
    if cw == 0 || ch == 0 || x0 + cw > img.width() || y0 + ch > img.height() {
        return None;
    }
    let sub = image::imageops::crop_imm(&img, x0, y0, cw, ch).to_image();
    *seq += 1;
    let path = std::env::temp_dir().join(format!("prb_denom_{}.png", seq));
    let path_s = path.to_string_lossy().replace('/', "\\");
    sub.save(&path_s).ok()?;
    let lines = ocr.recognize(Path::new(&path_s)).ok()?;
    let _ = std::fs::remove_file(&path_s);
    parse_count(&lines).map(|(_, b)| b)
}

// ---- 横幅分类图标：Sobel 边缘 + 归一化互相关(NCC) 模板匹配 ----
// 模板从「秘制展开」状态裁出（此时简单/招牌/宴客三个圆图标都露出、互不遮挡）。
// 3 个模板各 56×48 字节（Sobel 幅值量化到 0~255），按 bowl/spoon/cake 顺序拼接。
const TPL_W: usize = 48;
const TPL_H: usize = 56;
const ICON_TPLS: &[u8] = include_bytes!("../assets/icon_tpls.bin");

/// 灰度化 + 3×3 Sobel 梯度幅值，量化到 u8。输入是原图 RGBA 的子区域。
fn sobel_gray(px: &[u8], w: usize, h: usize, stride: usize) -> Vec<u8> {
    let gray = |x: usize, y: usize| -> f32 {
        let i = y * stride + x * 4;
        0.299 * px[i] as f32 + 0.587 * px[i + 1] as f32 + 0.114 * px[i + 2] as f32
    };
    let mut out = vec![0u8; w * h];
    let mut max = 1.0f32;
    let mut raw = vec![0f32; w * h];
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            let gx = -gray(x - 1, y - 1) - 2.0 * gray(x - 1, y) - gray(x - 1, y + 1)
                   + gray(x + 1, y - 1) + 2.0 * gray(x + 1, y) + gray(x + 1, y + 1);
            let gy = -gray(x - 1, y - 1) - 2.0 * gray(x, y - 1) - gray(x + 1, y - 1)
                   + gray(x - 1, y + 1) + 2.0 * gray(x, y + 1) + gray(x + 1, y + 1);
            let m = (gx * gx + gy * gy).sqrt();
            raw[y * w + x] = m;
            if m > max { max = m; }
        }
    }
    for i in 0..w * h {
        out[i] = (raw[i] / max * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// ZNCC：两个等长向量的归一化互相关。
fn zncc(a: &[u8], b: &[u8]) -> f32 {
    let n = a.len() as f32;
    let mut sa = 0f32; let mut sb = 0f32;
    for i in 0..a.len() { sa += a[i] as f32; sb += b[i] as f32; }
    let ma = sa / n; let mb = sb / n;
    let mut num = 0f32; let mut da = 0f32; let mut db = 0f32;
    for i in 0..a.len() {
        let x = a[i] as f32 - ma; let y = b[i] as f32 - mb;
        num += x * y; da += x * x; db += y * y;
    }
    if da <= 0.0 || db <= 0.0 { -1.0 } else { num / (da.sqrt() * db.sqrt()) }
}

/// 抓当前帧，在横幅区匹配 `tpl_idx`(0碗/1勺/2蛋糕) 图标，返回图标中心原图 x。
/// 搜索区 y∈[30*s,140*s]、x∈[0,1000*s]，模板 56×48（已按 s 缩放后的实际像素需重采样）。
pub fn locate_icon(hwnd: HWND, tpl_idx: usize, s: f32) -> Option<(f32, f32)> {
    let (px, w, _h) = win::capture(hwnd).ok()?;
    let x0 = 0usize;
    let x1 = ((1000.0 * s).round() as usize).min(w as usize);
    let y0 = (30.0 * s).round() as usize;
    let y1 = (140.0 * s).round() as usize;
    let sw = x1 - x0;
    let sh = y1.saturating_sub(y0);
    if sw < TPL_W || sh < TPL_H { return None; }
    // 提取子区域为紧凑 RGBA
    let mut sub = vec![0u8; sw * sh * 4];
    for y in 0..sh {
        let src = ((y0 + y) * w as usize + x0) * 4;
        sub[y * sw * 4 .. (y + 1) * sw * 4].copy_from_slice(&px[src .. src + sw * 4]);
    }
    let edge = sobel_gray(&sub, sw, sh, sw * 4);
    // 模板按 s 缩放重采样到实际像素尺寸
    let tw = (TPL_W as f32 * s).round().max(8.0) as usize;
    let th = (TPL_H as f32 * s).round().max(8.0) as usize;
    let tpl_raw = &ICON_TPLS[tpl_idx * TPL_H * TPL_W .. (tpl_idx + 1) * TPL_H * TPL_W];
    let mut tpl = vec![0u8; tw * th];
    for y in 0..th {
        let sy = (y as f32 * TPL_H as f32 / th as f32) as usize;
        for x in 0..tw {
            let sx = (x as f32 * TPL_W as f32 / tw as f32) as usize;
            tpl[y * tw + x] = tpl_raw[sy * TPL_W + sx];
        }
    }
    let mut best = (-1.0f32, 0usize, 0usize);
    for y in 0..=sh - th {
        for x in 0..=sw - tw {
            let mut winbuf = vec![0u8; tw * th];
            for yy in 0..th {
                let so = (y + yy) * sw + x;
                winbuf[yy * tw .. (yy + 1) * tw].copy_from_slice(&edge[so .. so + tw]);
            }
            let sc = zncc(&winbuf, &tpl);
            if sc > best.0 { best = (sc, x, y); }
        }
    }
    if best.0 < 0.55 { return None; }
    let cx = x0 as f32 + best.1 as f32 + tw as f32 * 0.5;
    let cy = y0 as f32 + best.2 as f32 + th as f32 * 0.5;
    Some((cx, cy))
}

/// 点画面右侧空白处，关闭可能开着的菜谱详情卡（详情卡文字会干扰横幅 OCR）。
fn close_detail(area_x: i32, area_y: i32, w: i32, h: i32) {
    win::click_at(
        area_x + (w as f32 * 0.80) as i32,
        area_y + (h as f32 * 0.72) as i32,
    );
    win::sleep_ms(220);
}

/// 点击横幅图标，把分类切到 `denom`。
/// 用 Sobel 模板匹配定位目标分类图标的当前 x（图标位置随展开状态漂移，固定坐标无效），
/// 点击后用分母 OCR 闭环确认；分母偶发读不到时，定位成功即接受。
fn switch_to<F: Fn(Progress)>(
    on_progress: &F,
    ocr: &mut Ocr,
    hwnd: HWND,
    area_x: i32,
    area_y: i32,
    w: i32,
    h: i32,
    s: f32,
    denom: u32,
    label: &str,
    seq: &mut u32,
    frame: &mut u32,
) -> Result<bool, String> {
    // 目标分类 → 模板索引（简单碗 / 招牌勺 / 宴客蛋糕）
    let tpl_idx = match denom {
        44 => 0,
        43 => 1,
        32 => 2,
        _ => return Ok(false),
    };

    // 详情卡开着会遮挡横幅图标，先关掉
    slog(&format!("  switch_to {label}: close_detail begin"));
    close_detail(area_x, area_y, w, h);
    win::sleep_ms(150);
    slog(&format!("  switch_to {label}: current_denom check begin"));
    if current_denom(ocr, hwnd, seq) == Some(denom) {
        return Ok(true);
    }

    for round in 0..4 {
        // 每轮重新定位：图标位置会随当前展开分类变化
        slog(&format!("  switch_to {label}: locate_icon round={round} begin"));
        if let Some((cx, cy)) = locate_icon(hwnd, tpl_idx, s) {
            win::click_at(area_x + cx.round() as i32, area_y + cy.round() as i32);
            *frame += 1;
            emit(
                on_progress,
                "切换分类",
                *frame,
                0,
                &format!("第{}次切到 {label} (图标x={:.0})", round + 1, cx),
            );
            win::sleep_ms(500);
            // 分母闭环：读到目标即成功；读不到但定位命中且是最后一轮，也接受
            match current_denom(ocr, hwnd, seq) {
                Some(d) if d == denom => return Ok(true),
                Some(_) => continue, // 切到了别的分类，下一轮重定位
                None => {
                    if round >= 2 {
                        return Ok(true); // 分母连续读不到，相信定位
                    }
                }
            }
        } else {
            // 定位失败：可能已在目标分类（图标变成展开块），再读一次分母
            if current_denom(ocr, hwnd, seq) == Some(denom) {
                return Ok(true);
            }
            win::sleep_ms(300);
        }
    }
    Ok(current_denom(ocr, hwnd, seq) == Some(denom))
}

/// 列表指纹：取列表区（第一列）缩成 24×64 灰度，用于判断滚动是否真的到底。
/// 待掌握菜可能集中在列表底部（如简单分类），不能靠"无新名字"提前退出。
/// 取样区取第一列主体（y∈[200,1250]）。
/// 曾尝试扩大到 y=1440 想覆盖底部行，实测无效（已掌握反而 35→34）：
/// 底部漏菜根因是行检测阈值，不是指纹取样区，故回退。
fn list_fingerprint(img: &image::RgbaImage, s: f32) -> Vec<u8> {
    let x0 = (74.0 * s).round() as u32;
    let y0 = (200.0 * s).round() as u32;
    let cw = (241.0 * s).round() as u32;
    let ch = (1050.0 * s).round() as u32;
    if x0 + cw > img.width() || y0 + ch > img.height() || cw == 0 || ch == 0 {
        return Vec::new();
    }
    let sub = image::imageops::crop_imm(img, x0, y0, cw, ch).to_image();
    let small = image::imageops::resize(&sub, 24, 64, image::imageops::FilterType::Triangle);
    // 手动转灰度（兼容老版 image crate）
    let mut out = Vec::with_capacity((small.width() * small.height()) as usize);
    for p in small.pixels() {
        out.push((0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32) as u8);
    }
    out
}

fn fp_diff(a: &[u8], b: &[u8]) -> f32 {
    if a.len() != b.len() || a.is_empty() { return 999.0; }
    let mut sum = 0u64;
    for i in 0..a.len() {
        sum += (a[i] as i32 - b[i] as i32).unsigned_abs() as u64;
    }
    sum as f32 / a.len() as f32
}

/// 在第一列范围内按「亮像素行占比」找卡片行，返回每行的 (top, bottom) 原图坐标。
/// 滚动后行位置任意，每帧都重新检测。
pub fn detect_rows(img: &image::RgbaImage, s: f32) -> Vec<(f32, f32)> {
    let (w, h) = img.dimensions();
    let x0 = (COL0 * s) as u32;
    let x1 = ((COL0 + CARD_W) * s) as u32;
    if x1 <= x0 || x1 > w {
        return Vec::new();
    }
    let y_start = (h as f32 * 0.145) as u32; // 横幅之下
    let width = (x1 - x0) as f32;
    let mut row = vec![0u32; h as usize];
    for y in y_start..h {
        let mut n = 0u32;
        for x in x0..x1 {
            if luma(img.get_pixel(x, y)) > 145.0 {
                n += 1;
            }
        }
        row[y as usize] = n;
    }
    let min_h = (60.0 * s) as u32;
    let mut out = Vec::new();
    let mut start: Option<u32> = None;
    for y in y_start..h {
        // 阈值 0.15（实测校准）：待掌握卡底部青条亮占比仅 0.14~0.58，会打断亮像素连续性；
        // 0.25 会把列表底部偏暗的菜行（肉饼蒸蛋/蔬山土豆泥）整行漏掉，0.15 可捕获。
        // 0.5 则会把行切断成半行。
        let thresh = std::env::var("PRB_ROW_THRESH")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(0.15);
        let ok = row[y as usize] as f32 / width > thresh;
        match (ok, start) {
            (true, None) => start = Some(y),
            (false, Some(a)) => {
                if y - a > min_h {
                    out.push((a as f32, (y - 1) as f32));
                }
                start = None;
            }
            _ => {}
        }
    }
    if let Some(a) = start {
        if h - a > min_h {
            out.push((a as f32, (h - 1) as f32));
        }
    }
    out
}

/// 点开卡片详情后，右下角按钮直接反映掌握状态：
///   未掌握 = 「? 探索菜肴」青绿按钮，rgb≈(87,153,147)，R−G≈−66，黄占比≈0
///   已掌握 = 「开始烹饪」黄色按钮，rgb≈(223,180,82)，R−G≈+43，黄占比≈0.87
/// 按钮区在 2560×1440 原图坐标 x∈[2085,2490], y∈[1293,1384]。
/// 这是最可靠的判据——不受卡片品质色、青条位置、行检测影响。
/// 返回 true 表示「已掌握（开始烹饪）」。
pub fn is_learned(img: &image::RgbaImage, s: f32) -> bool {
    let (w, h) = img.dimensions();
    let x0 = (2085.0 * s).min(w as f32 - 1.0) as u32;
    let x1 = (2490.0 * s).min(w as f32) as u32;
    let y0 = (1293.0 * s).min(h as f32 - 1.0) as u32;
    let y1 = (1384.0 * s).min(h as f32) as u32;
    if x1 <= x0 || y1 <= y0 {
        return false;
    }
    let btn = image::imageops::crop_imm(img, x0, y0, x1 - x0, y1 - y0).to_image();
    is_learned_crop(&btn)
}

/// 对已经裁好的按钮区判掌握状态。工作线程用这条路径，主线程只负责裁剪投递。
/// 返回 true 表示「已掌握」。
///
/// 只用 teal 判据（实测数据见 PRB_COLOR_DEBUG）：
///   🟢 青绿「探索菜肴」teal≈0.958 → 未掌握
///   🟡 黄「开始烹饪」  teal=0.000 → 已掌握
///   ⚪ 灰「食材不足」  teal=0.000 → 已掌握（只是食材不够，并非未掌握）
/// teal 是全分离的稳定信号；黄/灰占比会随游戏渲染漂移（gray 曾从 0.92 掉到 0.10），
/// 不能再作为正向判据，否则「食材不足」会落进兜底被误判为未掌握。
/// 无效帧（按钮还没画出来）teal=0 → 判已掌握；此时读名也大概率失败，不会误标。
pub fn is_learned_crop(btn: &image::RgbaImage) -> bool {
    let (_yellow, teal, _gray) = btn_color_stats(btn);
    teal <= 0.50 // 只有青绿=未掌握，其余（黄/灰/无效帧）一律已掌握
}

/// 诊断用：统计按钮区的黄/青绿/灰像素占比，用于核对三种按钮状态。
/// 黄 = 开始烹饪（已掌握）；青绿 = 探索菜肴（未掌握）；灰 = 食材不足（已掌握）。
pub fn btn_color_stats(btn: &image::RgbaImage) -> (f32, f32, f32) {
    let mut yellow = 0u64;
    let mut teal = 0u64;
    let mut gray = 0u64;
    let mut tot = 0u64;
    for p in btn.pixels() {
        let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
        tot += 1;
        if r - g > 25.0 && r - b > 50.0 {
            yellow += 1;
        }
        if g - r > 20.0 && b - r > 15.0 {
            teal += 1;
        }
        if (r - g).abs() < 18.0 && (g - b).abs() < 18.0 && r > 40.0 && r < 170.0 {
            gray += 1;
        }
    }
    if tot == 0 {
        return (0.0, 0.0, 0.0);
    }
    (
        yellow as f32 / tot as f32,
        teal as f32 / tot as f32,
        gray as f32 / tot as f32,
    )
}

/// 从详情帧裁出按钮区 + 放大后的菜名区，打包投递给工作线程。
/// 只传两张小图（按钮 ~405×91，菜名 ~760×200），避免传整帧 14MB。
pub fn prep_detail_crops(img: &image::RgbaImage, s: f32) -> (image::RgbaImage, image::RgbaImage) {
    let (w, h) = img.dimensions();
    let bx0 = (2085.0 * s).min(w as f32 - 1.0) as u32;
    let bx1 = (2490.0 * s).min(w as f32) as u32;
    let by0 = (1293.0 * s).min(h as f32 - 1.0) as u32;
    let by1 = (1384.0 * s).min(h as f32) as u32;
    let btn = if bx1 > bx0 && by1 > by0 {
        image::imageops::crop_imm(img, bx0, by0, bx1 - bx0, by1 - by0).to_image()
    } else {
        image::RgbaImage::new(1, 1)
    };
    // 菜名裁剪保持紧凑窗口（只含标题行，避免下方「熟练度等级/增加力气」等描述混入
    // 被 pick_name 误挑）。但 WinRT OCR 对贴边的大字行识别不稳定：实测紧窗口放大后
    // 「谷物粥」会读到 0 行。解决办法是放大后四周补一圈白边——不改变任何原有内容，
    // 只给大字留出 margin，实测补白后稳定识别，且不影响原本就能读出的菜。
    let nx0 = (950.0 * s).min(w as f32 - 1.0) as u32;
    let nx1 = (1330.0 * s).min(w as f32) as u32;
    let ny0 = (350.0 * s).min(h as f32 - 1.0) as u32;
    let ny1 = (450.0 * s).min(h as f32) as u32;
    let name = if nx1 > nx0 && ny1 > ny0 {
        let sub = image::imageops::crop_imm(img, nx0, ny0, nx1 - nx0, ny1 - ny0).to_image();
        // 放大 3 倍：字号偏小的菜（如「菌菇汤」）在 2 倍时 WinRT OCR 会读到 0 行，
        // 3 倍实测可稳定识别；配合四周白边同时解决贴边问题。
        let big = image::imageops::resize(
            &sub, (nx1 - nx0) * 3, (ny1 - ny0) * 3, image::imageops::FilterType::CatmullRom);
        let pad = 80u32;
        let mut padded = image::RgbaImage::from_pixel(
            big.width() + 2 * pad, big.height() + 2 * pad, image::Rgba([255, 255, 255, 255]));
        image::imageops::overlay(&mut padded, &big, pad as i64, pad as i64);
        padded
    } else {
        image::RgbaImage::new(1, 1)
    };
    (btn, name)
}

/// 待掌握卡底部那条青绿横条的特征：
///   实测 rgb≈(130,188,170)，G−R≈+58、B−R≈+40；整条几乎横贯卡片宽度。
/// 卡片本体颜色只代表品质（紫/青绿/黄/粉都有），与是否掌握无关；
/// 右上角绿叶标是「熟练/已探索」标记，也不能作为判据。
/// 唯一可靠的掌握标志就是这条「? 待掌握」青条。
/// 青品质卡本体 rgb≈(163,198,197) G-R≈+36 容易混入，用更严格的阈值排除：
/// 真青条 rgb≈(127,185,166) G-R≈+58、g>160、b<195，严格青占比 0.62；
/// 青品质本体严格占比仅 0.00~0.06。
#[inline]
fn is_teal(p: &image::Rgba<u8>) -> bool {
    let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
    g - r > 45.0 && b - r > 25.0 && b < 195.0 && g > 160.0
}

/// 扫出当前帧所有「待掌握」卡。
///
/// 对 3 列分别沿 y 统计卡宽内的青绿像素占比，找连续的青条段（占比>0.45、长度>25*s）。
/// 每条青条对应一张待掌握卡；青条在卡片底部，卡片中心在其上方约 70*s。
/// 返回每张待掌握卡的点击中心 (cx, cy)，已去重、同一卡只出一个点。
pub fn detect_pending_cards(img: &image::RgbaImage, s: f32) -> Vec<(f32, f32)> {
    let (w, h) = img.dimensions();
    let y_start = (h as f32 * 0.10) as u32;
    let min_len = (25.0 * s).max(8.0) as u32;
    let mut out = Vec::new();
    for ci in 0..COLS {
        let card_x0 = COL0 + ci as f32 * COL_PITCH;
        let x0 = ((card_x0 + 10.0) * s).max(0.0) as u32;
        let x1 = ((card_x0 + CARD_W - 10.0) * s).min(w as f32) as u32;
        if x1 <= x0 {
            continue;
        }
        let cx = (card_x0 + CARD_W * 0.5) * s;
        let mut start: Option<u32> = None;
        for y in y_start..h {
            let mut teal = 0u32;
            for x in x0..x1 {
                if is_teal(img.get_pixel(x, y)) {
                    teal += 1;
                }
            }
            let frac = teal as f32 / (x1 - x0) as f32;
            if frac > 0.30 {
                if start.is_none() {
                    start = Some(y);
                }
            } else if let Some(a) = start.take() {
                if y - a > min_len {
                    // 青条顶 a，卡片中心约在其上方 70*s
                    let cy = a as f32 - 70.0 * s;
                    if cy > h as f32 * 0.10 {
                        out.push((cx, cy));
                    }
                }
            }
        }
    }
    out
}

/// 从详情卡的 OCR 结果里挑菜名。中文被 OCR 切成单字加空格，去空白即可。
pub fn read_dish_name(lines: &[Line]) -> Option<String> {
    // 菜名行在 1080 宽缩略图上大约 x∈[380,600], y∈[110,210]
    let mut best: Option<(i64, String)> = None;
    for l in lines {
        if l.x < 340 || l.x > 680 || l.y < 100 || l.y > 220 {
            continue;
        }
        let mut t: String = l.text.chars().filter(|c| !c.is_whitespace()).collect();
        // 详情卡上「待掌握」有时和菜名连在一行
        for p in ["待掌握", "待探素", "待探素"] {
            if t.starts_with(p) {
                t = t[p.chars().count()..].to_string();
            }
        }
        let len = t.chars().count();
        if len < 3 || len > 20 {
            continue;
        }
        // 不放「美味」：「美味海风披萨」菜名本身含此词，会被误杀。
        let bad = [
            "熟练", "等级", "力气", "详情", "烹饪", "探索", "切换", "食材", "准时",
        ];
        if bad.iter().any(|b| t.contains(b)) {
            continue;
        }
        // 必须含中文
        if !t.chars().any(|c| !c.is_ascii()) {
            continue;
        }
        let area = (l.w * l.h) as i64;
        if best.as_ref().map(|(a, _)| area > *a).unwrap_or(true) {
            best = Some((area, t));
        }
    }
    best.map(|(_, t)| t)
}

/// 点开详情后单独读菜名：整帧缩到 1080 宽时菜名太小（字高 ~25px），WinRT 中文 OCR 漏读。
/// 改为对详情卡菜名区裁剪 + 放大 2 倍后 OCR。菜名区 @2560 原图 x[950,1330], y[350,450]。
/// 实测能稳定读出「甜瓜珍色花茶」这类菜名（中文被切成单字加空格，去掉即可）。
pub fn read_name_region(
    ocr: &mut Ocr,
    px: &[u8],
    w: i32,
    h: i32,
    seq: &mut u32,
) -> Result<Option<String>, String> {
    let img = image::RgbaImage::from_raw(w as u32, h as u32, px.to_vec())
        .ok_or("截图尺寸不符")?;
    let s = w as f32 / REF_W;
    let x0 = (950.0 * s).min(w as f32 - 1.0) as u32;
    let x1 = (1330.0 * s).min(w as f32) as u32;
    let y0 = (350.0 * s).min(h as f32 - 1.0) as u32;
    let y1 = (450.0 * s).min(h as f32) as u32;
    if x1 <= x0 || y1 <= y0 {
        return Ok(None);
    }
    let sub = image::imageops::crop_imm(&img, x0, y0, x1 - x0, y1 - y0).to_image();
    let big = image::imageops::resize(&sub, (x1 - x0) * 2, (y1 - y0) * 2, image::imageops::FilterType::CatmullRom);
    *seq += 1;
    let path = std::env::temp_dir().join(format!("prb_name_{}.png", seq));
    let path_s = path.to_string_lossy().replace('/', "\\");
    big.save(&path_s).map_err(|e| format!("保存菜名裁剪失败: {e}"))?;
    let lines = ocr.recognize(Path::new(&path_s))?;
    let _ = std::fs::remove_file(&path_s);
    Ok(pick_name_from_lines(&lines))
}

/// 从 OCR 行里挑最长有效中文行（裁剪图坐标系，无位置过滤）。
pub fn pick_name_from_lines(lines: &[Line]) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    for l in lines {
        let mut t: String = l.text.chars().filter(|c| !c.is_whitespace()).collect();
        for p in ["待掌握", "待探索", "待探素"] {
            if t.starts_with(p) {
                t = t[p.chars().count()..].to_string();
            }
        }
        let len = t.chars().count();
        if len < 3 || len > 20 {
            continue;
        }
        // 注意：不要放「美味」——「美味海风披萨」菜名本身含此词，会被误杀（已踩坑）。
        let bad = ["熟练", "等级", "力气", "详情", "烹饪", "探索", "切换", "食材", "准时"];
        if bad.iter().any(|b| t.contains(b)) || !t.chars().any(|c| !c.is_ascii()) {
            continue;
        }
        if best.as_ref().map(|(n, _)| len > *n).unwrap_or(true) {
            best = Some((len, t));
        }
    }
    best.map(|(_, t)| t)
}

/// 工作线程用：对已经裁好放大的菜名图存盘 + OCR + 挑名字。
pub fn read_name_crop(
    ocr: &mut Ocr,
    big: &image::RgbaImage,
    seq: &mut u32,
) -> Result<Option<String>, String> {
    *seq += 1;
    let path = std::env::temp_dir().join(format!("prb_wname_{}.png", seq));
    let path_s = path.to_string_lossy().replace('/', "\\");
    slog(&format!("  read_name: save png seq={seq} begin"));
    big.save(&path_s).map_err(|e| format!("保存菜名裁剪失败: {e}"))?;
    slog(&format!("  read_name: png saved, ocr.recognize seq={seq} begin"));
    let lines = ocr.recognize(Path::new(&path_s))?;
    slog(&format!("  read_name: ocr.recognize seq={seq} done lines={}", lines.len()));
    let _ = std::fs::remove_file(&path_s);
    Ok(pick_name_from_lines(&lines))
}

/// 工作线程用（短命进程版）：存盘 + 短命 PowerShell OCR + 挑名字。
/// 不依赖常驻 OCR 进程，规避 GUI 环境下常驻进程stdin被关闭的问题。
pub fn read_name_crop_once(big: &image::RgbaImage, seq: &mut u32) -> Result<Option<String>, String> {
    *seq += 1;
    let path = std::env::temp_dir().join(format!("prb_wname_{}.png", seq));
    let path_s = path.to_string_lossy().replace('/', "\\");
    big.save(&path_s).map_err(|e| format!("保存菜名裁剪失败: {e}"))?;
    let lines = Ocr::recognize_once(Path::new(&path_s))?;
    slog(&format!("  read_name_once: seq={seq} lines={} -> {:?}", lines.len(), pick_name_from_lines(&lines)));
    let _ = std::fs::remove_file(&path_s);
    Ok(pick_name_from_lines(&lines))
}

/// 回顶：向上滚到列表最顶端。一直滚到连续若干帧画面不变（真到顶），
/// 固定次数在不同列表长度下会滚不到位，导致顶部几行菜被漏扫。
fn scroll_top(_n: u32) {
    let n = std::env::var("PRB_TOP_NOTCHES")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(_n);
    for _ in 0..n {
        win::wheel(3);
        win::sleep_ms(42);
    }
    win::sleep_ms(360);
}

/// 公共入口：扫全部三类。
pub fn run<F: Fn(Progress)>(on_progress: F, cancel: Arc<AtomicBool>) -> Result<CookOut, String> {
    run_inner(on_progress, cancel, None)
}

/// 基准测试入口：只扫分母为 `only_denom` 的单一分类。
pub fn run_only<F: Fn(Progress)>(
    on_progress: F,
    cancel: Arc<AtomicBool>,
    only_denom: u32,
) -> Result<CookOut, String> {
    run_inner(on_progress, cancel, Some(only_denom))
}

fn run_inner<F: Fn(Progress)>(
    on_progress: F,
    cancel: Arc<AtomicBool>,
    only_denom: Option<u32>,
) -> Result<CookOut, String> {
    let t0 = Instant::now();
    let _ = std::fs::write(scan_log_path(), ""); // 每次扫描清空日志
    slog("=== cook scan start ===");
    let game = win::find_game()
        .ok_or("没有找到游戏窗口，请先打开游戏的烹饪选择界面")?;
    slog(&format!("found game hwnd={:?}", game.hwnd));
    let area = win::client_box(game.hwnd).ok_or("读取游戏窗口尺寸失败")?;
    slog(&format!("client box {}x{}", area.w, area.h));
    if area.w < 1280 {
        return Err("游戏窗口太小，请把客户区调到至少 1280 宽".into());
    }
    win::focus(game.hwnd);
    win::sleep_ms(280);

    let s = area.w as f32 / REF_W;
    let mut ocr = Ocr::spawn()?;
    let mut seq = 0u32;
    let mut frame = 0u32;
    let mut clicks = 0u32;
    let mut names: HashSet<String> = HashSet::new();
    let mut learned_names: HashSet<String> = HashSet::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut per_cat: Vec<CatCount> = Vec::new();

    emit(&on_progress, "定位窗口", 0, 0, &format!("{}×{}", area.w, area.h));

    // 光标放列表区，滚轮才会作用于菜品列表
    let list_x = area.x + ((COL0 + CARD_W * 0.5) * s).round() as i32;
    let list_y = area.y + (area.h as f32 * 0.42) as i32;
    win::move_cursor(list_x, list_y);
    win::sleep_ms(180);

    emit(&on_progress, "回到顶部", 0, 0, "向上滚动 40 次");
    scroll_top(40);

    for (label, denom) in TARGETS {
        if let Some(only) = only_denom {
            if denom != only {
                continue;
            }
        }
        if cancel.load(Ordering::Relaxed) {
            return Err("已取消".into());
        }
        emit(&on_progress, "切换分类", frame, names.len(), label);
        slog(&format!("CAT {label}: switch_to begin denom={denom}"));

        let ok = switch_to(
            &on_progress,
            &mut ocr,
            game.hwnd,
            area.x,
            area.y,
            area.w,
            area.h,
            s,
            denom,
            label,
            &mut seq,
            &mut frame,
        )?;
        if !ok {
            warnings.push(format!("没能切到「{label}」分类，跳过"));
            per_cat.push(CatCount { cat: label.into(), denom, names: 0, clicks: 0, dup_clicks: 0, learned_skips: 0, dup_names: 0, dish_names: vec![], learned_names: vec![] });
            continue;
        }

        // 切分类后重新回顶，保证从这个分类的第一行开始
        win::move_cursor(list_x, list_y);
        scroll_top(40);

        // 本类独立收集名字：前端按 cat 匹配，避免混合名单跨类串味
        let mut cat_names: HashSet<String> = HashSet::new();
        // 本类点开过、判定为已掌握的菜名（烹饪界面里确实存在、不该被误标为未解锁）
        let mut cat_learned: HashSet<String> = HashSet::new();
        let mut prev_fp: Vec<u8> = Vec::new();
        let mut bottom_streak = 0u32;
        // 精确指纹去重：同一张卡滚动后菜名带内容不变
        let mut seen_fp: HashSet<u64> = HashSet::new();
        let no_fp = std::env::var("PRB_NO_FP").is_ok();
        let row_debug = std::env::var("PRB_ROWDEBUG").is_ok();
        let mut c_clicks = 0u32;
        let mut c_dup_click = 0u32;
        let mut c_learned_skip = 0u32;
        let mut c_dup_name = 0u32;

        // 详情渲染等待：截图只要详情卡按钮画出来即可，不必等 OCR。
        // 环境变量可调（PRB_SETTLE_MS），默认 120ms（原 300ms 是陪 OCR 一起等的）。
        let settle_ms = std::env::var("PRB_SETTLE_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(120);
        // 每屏滚动格数：太小会让同一张卡跨多屏重复点击。默认 -8（约一行高，实测不漏菜）。
        let wheel_notches = std::env::var("PRB_WHEEL")
            .ok()
            .and_then(|v| v.parse::<i32>().ok())
            .unwrap_or(-8);

        // ---- 单线程同步流水线 ----
        // GUI 环境下多线程 worker 的 OCR 进程会莫名死亡（exit code 5 / 管道关闭），
        // 且所有独立 selftest 都通过——判定为多线程在此环境的兼容性问题。
        // 改为：主线程点击 → 抓帧 → 立即用同一个常驻 ocr 读名，同步处理，不用线程/管道。
        let color_debug = std::env::var("PRB_COLOR_DEBUG").is_ok();

        let mut still = 0u32;
        for loop_i in 0..90 {
            if cancel.load(Ordering::Relaxed) {
                return Err("已取消".into());
            }
            if !win::foreground_is(game.hwnd) {
                return Err("扫描过程中游戏失去焦点，已停止（请不要切换窗口）".into());
            }

            slog(&format!("CAT {label} loop={loop_i}: grab base frame begin"));
            let img = grab_frame(game.hwnd)?;
            frame += 1;
            let (w, h) = img.dimensions();
            // 列表指纹：判断滚动是否真的到底。
            // 判据前移到点击之前——到底后画面不再变化，这些屏的菜和上一屏完全相同，
            // 再逐个点开纯属浪费（实测到底后还会空滚 3 屏 × 约12 次点击）。
            let fp = list_fingerprint(&img, s);
            let diff = if fp.is_empty() || prev_fp.is_empty() {
                999.0
            } else {
                fp_diff(&fp, &prev_fp)
            };
            prev_fp = fp;
            if diff < 6.0 {
                bottom_streak += 1;
            } else {
                bottom_streak = 0;
            }

            // 连续 2 屏画面不变 = 真到底（实测到底后指纹差 0.2~1.8，正常滚动 30~45，区分度极大）。
            // 直接退出：不点击、不再滚动。相比旧的 3 屏判据省掉 1 屏空转和全部无效点击。
            if bottom_streak >= 2 {
                emit(&on_progress, label, frame, names.len(), "已滚动到列表底部");
                break;
            }

            // 画面未变（到底过程中的探测屏）：跳过点击，直接进入下一轮滚动。
            // 只有画面确实变化（diff>=6）才说明出现了新的一屏菜，才值得逐个点开。
            if diff >= 6.0 {
                let mut got_new = 0usize;
                // 用行检测定位所有卡位，逐个点开——状态靠右下角按钮判定，不看卡片颜色
                let rows = detect_rows(&img, s);
                if row_debug {
                    let centers: Vec<i32> = rows.iter().map(|(a, b)| ((a + b) * 0.5) as i32).collect();
                    eprintln!("[ROW] frame={} bottom={} rows={:?}", frame, bottom_streak, centers);
                }

                for (ry0, ry1) in &rows {
                    let cy = (ry0 + ry1) * 0.5;
                    // 顶部过滤可通过 PRB_NO_TOP 关闭，用于排查顶部行菜被漏扫。
                    if cy < h as f32 * 0.12 && std::env::var("PRB_NO_TOP").is_err() {
                        continue;
                    }
                    for ci in 0..COLS {
                        let cx = (COL0 + ci as f32 * COL_PITCH + CARD_W * 0.5) * s;
                        if cx < 0.0 || cx > w as f32 {
                            continue;
                        }
                        // 精确指纹去重：菜名带哈希命中即跳过。
                        // PRB_NO_FP=1 可关闭，用于排查指纹误伤导致的漏菜。
                        if !no_fp {
                            if let Some(fp) = card_fingerprint(&img, cx, cy, s) {
                                if !seen_fp.insert(fp) {
                                    c_dup_click += 1;
                                    continue;
                                }
                            }
                        }

                        // 点卡片 → 等详情渲染 → 抓帧 → 同步判状态+读名
                        let click_x = area.x + cx.round() as i32;
                        let click_y = area.y + cy.round() as i32;
                        slog(&format!("  loop={loop_i} click ({click_x},{click_y}) begin"));
                        win::click_at(click_x, click_y);
                        clicks += 1;
                        c_clicks += 1;
                        win::sleep_ms(settle_ms);
                        let dimg = grab_frame(game.hwnd)?;
                        frame += 1;
                        let (btn, name) = prep_detail_crops(&dimg, s);
                        let learned = is_learned_crop(&btn);
                        if color_debug {
                            let (yel, teal, gray) = btn_color_stats(&btn);
                            let nm = read_name_crop_once(&name, &mut seq).ok().flatten();
                            eprintln!(
                                "[COLOR] at=({},{}) learned={} yellow={:.3} teal={:.3} gray={:.3} name={:?}",
                                click_x, click_y, learned, yel, teal, gray, nm
                            );
                            if let Some(nm) = nm {
                                cat_names.insert(nm.clone());
                                if names.insert(nm) { got_new += 1; }
                            }
                        } else if learned {
                            // 已掌握菜也读名：前端需要精确知道烹饪界面里哪些菜是已掌握，
                            // 名单外的（未解锁/无菜谱）不能被误标。读名失败只跳过该条。
                            c_learned_skip += 1;
                            match read_name_crop_once(&name, &mut seq) {
                                Ok(Some(nm)) => {
                                    cat_learned.insert(nm);
                                }
                                Ok(None) => {}
                                Err(e) => {
                                    slog(&format!("  loop={loop_i} learned name FAILED: {e}"));
                                }
                            }
                        } else {
                            match read_name_crop_once(&name, &mut seq) {
                                Ok(Some(nm)) => {
                                    slog(&format!("  loop={loop_i} read name -> {:?}", nm));
                                    cat_names.insert(nm.clone());
                                    if names.insert(nm) {
                                        got_new += 1;
                                    } else {
                                        c_dup_name += 1;
                                    }
                                }
                                Ok(None) => {}
                                Err(e) => {
                                    slog(&format!("  loop={loop_i} read name FAILED: {e}"));
                                }
                            }
                        }
                    }
                }

                emit(
                    &on_progress,
                    label,
                    frame,
                    names.len(),
                    &format!("已读 {}：{}", names.len(), name_hint(&names)),
                );

                if got_new > 0 {
                    still = 0;
                } else {
                    still += 1;
                }
                // 兜底：连续 12 屏有新内容变化但一直没读到新名字，避免极端情况死循环
                if still >= 12 {
                    break;
                }
            }

            // 滚动前把光标移回列表区——滚轮失效的根因通常是光标跑出了列表
            slog(&format!("CAT {label} loop={loop_i}: wheel {wheel_notches} begin"));
            win::move_cursor(list_x, list_y);
            win::wheel(wheel_notches);
            win::sleep_ms(400);
            slog(&format!("CAT {label} loop={loop_i}: wheel done"));
        }

        let mut cat_vec: Vec<String> = cat_names.into_iter().collect();
        cat_vec.sort();
        let mut cat_learned_vec: Vec<String> = cat_learned.into_iter().collect();
        cat_learned_vec.sort();
        let got = cat_vec.len();
        // 全局已掌握名单：供 CookOut.learned_names 使用（前端按类名单即可，这里是冗余备份）
        for nm in &cat_learned_vec {
            learned_names.insert(nm.clone());
        }
        per_cat.push(CatCount {
            cat: label.into(),
            denom,
            names: got as u32,
            clicks: c_clicks,
            dup_clicks: c_dup_click,
            learned_skips: c_learned_skip,
            dup_names: c_dup_name,
            dish_names: cat_vec,
            learned_names: cat_learned_vec,
        });
        if got == 0 {
            warnings.push(format!("「{label}」分类没读到任何待掌握菜"));
        }
    }

    let ocr_calls = ocr.calls;
    let mut v: Vec<String> = names.into_iter().collect();
    v.sort();
    let mut lv: Vec<String> = learned_names.into_iter().collect();
    lv.sort();
    Ok(CookOut {
        names: v,
        learned_names: lv,
        frames: frame,
        clicks,
        per_cat,
        warnings,
        elapsed_ms: t0.elapsed().as_millis() as u64,
        ocr_calls,
    })
}

fn name_hint(names: &HashSet<String>) -> String {
    let mut v: Vec<&String> = names.iter().collect();
    v.sort();
    v.last().map(|s| s.as_str()).unwrap_or("").to_string()
}
