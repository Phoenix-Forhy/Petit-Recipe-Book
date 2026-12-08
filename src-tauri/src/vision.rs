//! 棋盘格定位与三态判定。
//!
//! 设计要点：不假设固定网格，而是用「组头 + 组内已解锁数量」做自校准：
//! 组头给出 `炒菜 4/9`，本组最多 9 格、其中 4 格已解锁，
//! 于是把本组所有菜格的饱和度排序后取前 4 判为已解锁，彻底免去阈值调参。

pub const REF_W: f32 = 1920.0;

/// 参考分辨率（1920×1080）下的布局常数
pub const COL_FIRST: f32 = 257.0;
pub const COL_PITCH: f32 = 276.6;
pub const COLS: usize = 6;
pub const ROW_FROM_HEADER: f32 = 284.0;
pub const ROW_PITCH: f32 = 297.0;

#[derive(Clone, Debug)]
pub struct Line {
    pub text: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Debug)]
pub struct CellHit {
    pub group: String,
    pub col: usize,
    /// 稀有度标签所在行的 y（帧内坐标）
    pub y: f32,
    pub cx: f32,
    /// 盘子区域的饱和度均值，越大越像"彩色/已解锁"
    pub sat: f32,
    /// 影子区域的饱和度均值（灰度化后也会掉，作为辅助证据）
    pub sat_shadow: f32,
    pub name: Option<String>,
}

#[derive(Clone, Debug)]
pub struct GroupHit {
    pub name: String,
    pub unlocked: u32,
    pub total: u32,
    pub header_y: f32,
}

#[derive(Clone, Debug, Default)]
pub struct FrameAnalysis {
    pub top: Option<(u32, u32)>,
    pub groups: Vec<GroupHit>,
    pub cells: Vec<CellHit>,
    pub scale: f32,
}

fn squash(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

fn parse_ratio(s: &str) -> Option<(u32, u32, String)> {
    let idx = s.rfind('/')?;
    let (left, right) = s.split_at(idx);
    let total: u32 = right[1..].chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().ok()?;
    let digits: String = left
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if digits.is_empty() {
        return None;
    }
    let unlocked: u32 = digits.parse().ok()?;
    let pos = left.len() - digits.len();
    let name = left[..pos].trim().to_string();
    Some((unlocked, total, name))
}

fn is_rarity_label(s: &str) -> bool {
    let n = s.chars().count();
    if n != 2 {
        return false;
    }
    let last = s.chars().last().unwrap_or(' ');
    matches!(last, '单' | '牌' | '客') || matches!(s, "自由" | "秘制" | "奇迹" | "神秘")
}

fn is_ui_noise(s: &str) -> bool {
    const BLOCK: [&str; 6] = ["收集度", "默认顺序", "分组", "FPS", "菜肴收集", "顺序"];
    BLOCK.iter().any(|k| s.contains(k))
}

fn saturation(r: u8, g: u8, b: u8) -> f32 {
    let mx = r.max(g).max(b) as f32;
    let mn = r.min(g).min(b) as f32;
    if mx <= 1.0 {
        0.0
    } else {
        (mx - mn) / mx
    }
}

fn box_sat(px: &[u8], w: i32, h: i32, x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
    let x0 = x0.max(0.0) as i32;
    let y0 = y0.max(0.0) as i32;
    let x1 = (x1 as i32).min(w - 1);
    let y1 = (y1 as i32).min(h - 1);
    if x1 <= x0 || y1 <= y0 {
        return 0.0;
    }
    let mut sum = 0.0f64;
    let mut n = 0u32;
    let step = (((x1 - x0) / 40).max(1), ((y1 - y0) / 40).max(1));
    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            let i = ((y * w + x) * 4) as usize;
            sum += saturation(px[i], px[i + 1], px[i + 2]) as f64;
            n += 1;
            x += step.0;
        }
        y += step.1;
    }
    if n == 0 {
        0.0
    } else {
        (sum / n as f64) as f32
    }
}

pub fn analyze(px: &[u8], w: i32, h: i32, lines: &[Line]) -> FrameAnalysis {
    let scale = w as f32 / REF_W;
    let mut out = FrameAnalysis {
        scale,
        ..Default::default()
    };
    let mut headers: Vec<GroupHit> = Vec::new();

    for line in lines {
        let text = squash(&line.text);
        if text.is_empty() || is_ui_noise(&text) {
            continue;
        }
        if let Some((unlocked, total, name)) = parse_ratio(&text) {
            if total == 0 {
                continue;
            }
            let clean: String = name
                .trim_start_matches(|c: char| !c.is_alphabetic())
                .to_string();
            if line.y as f32 <= h as f32 * 0.10 {
                out.top = Some((unlocked, total));
            } else if clean.chars().count() >= 2 && (line.y as f32) < h as f32 * 0.88 {
                headers.push(GroupHit {
                    name: clean,
                    unlocked,
                    total,
                    header_y: line.y as f32,
                });
            }
            continue;
        }
        // 菜名：排除过短、稀有度标签、纯符号、过长
        let chars = text.chars().count();
        if chars < 2 || chars > 10 || is_rarity_label(&text) {
            continue;
        }
        let alnum = text.chars().filter(|c| c.is_alphanumeric()).count();
        if alnum * 2 < chars {
            continue;
        }
        let cx = line.x as f32 + line.w as f32 / 2.0;
        let col_f = (cx - COL_FIRST * scale) / (COL_PITCH * scale);
        let col = col_f.round();
        if col < -0.4 || col > (COLS as f32 - 0.6) {
            continue;
        }
        let col = col.clamp(0.0, (COLS - 1) as f32) as usize;
        out.cells.push(CellHit {
            group: String::new(),
            col,
            y: line.y as f32,
            cx,
            sat: 0.0,
            sat_shadow: 0.0,
            name: Some(text),
        });
    }

    headers.sort_by(|a, b| a.header_y.partial_cmp(&b.header_y).unwrap());
    out.groups = headers.clone();

    // 菜格归属最近的组头（该组头在它上方）
    for cell in out.cells.iter_mut() {
        let owner = headers
            .iter()
            .rev()
            .find(|g| cell.y > g.header_y + 20.0 * scale);
        if let Some(g) = owner {
            cell.group = g.name.clone();
        }
    }

    // 采样：盘子核心区与底部影子区
    for cell in out.cells.iter_mut() {
        let half = 55.0 * scale;
        let top = cell.y - 165.0 * scale;
        let bot = cell.y - 60.0 * scale;
        cell.sat = box_sat(
            px,
            w,
            h,
            cell.cx - half,
            top,
            cell.cx + half,
            bot,
        );
        cell.sat_shadow = box_sat(
            px,
            w,
            h,
            cell.cx - 85.0 * scale,
            cell.y - 48.0 * scale,
            cell.cx + 85.0 * scale,
            cell.y - 10.0 * scale,
        );
    }

    out.cells.retain(|c| !c.group.is_empty());
    out
}

/// 估算两帧之间内容向上位移的像素数（滚动量），用于把各帧坐标拼接到同一"文档坐标"。
pub fn estimate_dy(prev: &[u8], pw: i32, ph: i32, cur: &[u8], cw: i32, ch: i32) -> f32 {
    if pw != cw || ph != ch || pw < 200 || ph < 200 {
        return 0.0;
    }
    let step = 4i32;
    let cols = pw / step;
    let band_y0 = (ph as f32 * 0.30) as i32;
    let band_h = (ph as f32 * 0.10) as i32;
    let band_rows = band_h / step;
    let max_d = ((ph as f32 * 0.55) as i32) / step;
    if cols < 8 || band_rows < 4 {
        return 0.0;
    }

    let gray_at = |px: &[u8], w: i32, x: i32, y: i32| -> i32 {
        let i = ((y * w + x) * 4) as usize;
        ((px[i] as i32 * 3 + px[i + 1] as i32 * 6 + px[i + 2] as i32) / 10).clamp(0, 255)
    };

    let mut prev_band = vec![0i32; (cols * band_rows) as usize];
    for by in 0..band_rows {
        for bx in 0..cols {
            prev_band[(by * cols + bx) as usize] =
                gray_at(prev, pw, bx * step, band_y0 + by * step);
        }
    }

    let strip_y0 = band_y0 - max_d * step;
    let strip_rows = band_rows + 2 * max_d;
    let mut cur_strip = vec![0i32; (cols * strip_rows) as usize];
    for sy in 0..strip_rows {
        let y = strip_y0 + sy * step;
        if y < 0 || y >= ch {
            continue;
        }
        for bx in 0..cols {
            cur_strip[(sy * cols + bx) as usize] = gray_at(cur, cw, bx * step, y);
        }
    }

    let mut best_d = 0i32;
    let mut best_sad = i64::MAX;
    for d in -max_d..=max_d {
        let mut sad = 0i64;
        for by in (0..band_rows).step_by(2) {
            let sy = by + max_d + d;
            if sy < 0 || sy >= strip_rows {
                sad = i64::MAX / 2;
                break;
            }
            for bx in (0..cols).step_by(2) {
                sad += (prev_band[(by * cols + bx) as usize]
                    - cur_strip[(sy * cols + bx) as usize])
                    .abs() as i64;
            }
        }
        if sad < best_sad {
            best_sad = sad;
            best_d = d;
        }
    }
    (best_d * step) as f32
}
