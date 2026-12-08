//! 棋盘格定位与三态判定。
//!
//! 两层自校准，都不靠人工调参：
//!
//! 1. **网格几何**：不写死列距行距，而是把 OCR 到的菜名位置当作格点样本做一维拟合
//!    （间距取相邻差归一到最接近整数倍后的中位数，相位取残差中位数），
//!    再吸附到参考锚点以保住"第几列"的绝对语义。换分辨率、界面不严格等比缩放都能自适应。
//! 2. **三态判定**：组头给出 `炒菜 4/9`，本组 9 格中 4 格已解锁，
//!    于是把本组所有菜格的饱和度排序后取前 4 判为已解锁，彻底免去阈值调参。

pub const REF_W: f32 = 1920.0;

/// 参考分辨率（1920×1080）下的布局常数，仅作为拟合的初值与兜底
pub const COL_FIRST: f32 = 257.0;
pub const COL_PITCH: f32 = 276.6;
pub const COLS: usize = 6;
pub const ROW_FROM_HEADER: f32 = 284.0;
pub const ROW_PITCH: f32 = 297.0;

/// 拟合出的（或沿用的）网格几何
#[derive(Clone, Debug)]
pub struct Geometry {
    pub scale: f32,
    pub col_pitch: f32,
    /// 第 0 列的 x 中心
    pub col0: f32,
    pub cols: usize,
    pub row_pitch: f32,
    /// 组头文字 y 到第 0 行标签 y 的偏移
    pub row0: f32,
    /// 拟合样本数，用于判断可信度（0 表示全用默认值）
    pub fits: u32,
}

impl Geometry {
    pub fn fallback(scale: f32) -> Self {
        Geometry {
            scale,
            col_pitch: COL_PITCH * scale,
            col0: COL_FIRST * scale,
            cols: COLS,
            row_pitch: ROW_PITCH * scale,
            row0: ROW_FROM_HEADER * scale,
            fits: 0,
        }
    }

    pub fn col_idx(&self, cx: f32) -> f32 {
        ((cx - self.col0) / self.col_pitch).round()
    }

    /// `off` = 菜名 y 减去所属组头的 y
    pub fn row_idx(&self, off: f32) -> f32 {
        ((off - self.row0) / self.row_pitch).round()
    }

    /// 到最近列格点的相对残差：0 = 正好命中，0.5 = 落在两列正中（必是噪声）
    pub fn col_residual(&self, cx: f32) -> f32 {
        if self.col_pitch <= 1.0 {
            return 0.0;
        }
        let t = (cx - self.col0) / self.col_pitch;
        (t - t.round()).abs()
    }

    pub fn row_residual(&self, off: f32) -> f32 {
        if self.row_pitch <= 1.0 {
            return 0.0;
        }
        let t = (off - self.row0) / self.row_pitch;
        (t - t.round()).abs()
    }
}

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
    /// 组内行号（0 起），已由几何换算好，调用方直接 `row*cols+col` 即得序号
    pub row: usize,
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
    /// 本帧使用的几何（首帧拟合后应回传给后续帧复用，避免逐帧漂移）
    pub geom: Geometry,
    /// 名称行数不足以拟合时的提示
    pub geom_note: Option<String>,
}

impl Default for Geometry {
    fn default() -> Self {
        Geometry::fallback(1.0)
    }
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

/// 菜名应当以字/数字/间隔点为主。OCR 在图标、边框上会吐出 `」0@@B]27` 这类串，
/// 这类串混进来会被算成一格，进而把列数撑大、把序号算错。
fn is_name_like(s: &str) -> bool {
    let mut good = 0usize;
    let mut total = 0usize;
    for c in s.chars() {
        total += 1;
        if c.is_alphanumeric() || c == '·' || c == '-' || c == '—' {
            good += 1;
        }
    }
    total > 0 && (good as f32) / (total as f32) >= 0.6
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

/// 一维等差格点拟合：返回（间距, 相位）。样本不足或发散时返回 None。
///
/// 做法：把相邻样本差归一到最接近的整数格（容忍缺格），中位数取间距；
/// 再以最小样本为原点算残差、取中位数得相位。对个别误识别点不敏感。
fn fit_lattice(vals: &[f32], expected: f32) -> Option<(f32, f32)> {
    if vals.len() < 4 || expected <= 1.0 {
        return None;
    }
    let mut sorted = vals.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    // 同一格内的多点（比如一行里几个字的框）合并
    sorted.dedup_by(|a, b| (*a - *b).abs() < expected * 0.15);
    if sorted.len() < 3 {
        return None;
    }

    let mut cands: Vec<f32> = Vec::new();
    for w2 in sorted.windows(2) {
        let d = w2[1] - w2[0];
        if d <= 0.0 {
            continue;
        }
        let m = (d / expected).round();
        if !(1.0..=10.0).contains(&m) {
            continue;
        }
        let c = d / m;
        // 容差放到 45%：超宽屏 UI 常按高度适配，实际间距会比"按宽度等比"的期望小不少
        if (c - expected).abs() / expected < 0.45 {
            cands.push(c);
        }
    }
    if cands.is_empty() {
        return None;
    }
    cands.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pitch = cands[cands.len() / 2];
    if pitch <= 1.0 {
        return None;
    }

    let base = sorted[0];
    let mut res: Vec<f32> = sorted
        .iter()
        .map(|v| {
            let t = (v - base) / pitch;
            (t - t.round()) * pitch
        })
        .collect();
    res.sort_by(|a, b| a.partial_cmp(b).unwrap());
    Some((pitch, base + res[res.len() / 2]))
}

/// 把拟合出的相位吸附到最近的参考锚点，保住"第几列 / 第几行"的绝对语义。
fn snap_phase(phase: f32, pitch: f32, anchor: f32) -> f32 {
    if pitch <= 1.0 {
        return anchor;
    }
    phase - ((phase - anchor) / pitch).round() * pitch
}

pub fn analyze(
    px: &[u8],
    w: i32,
    h: i32,
    lines: &[Line],
    hint: Option<&Geometry>,
) -> FrameAnalysis {
    let scale = w as f32 / REF_W;
    let mut out = FrameAnalysis {
        scale,
        geom: hint.cloned().unwrap_or_else(|| Geometry::fallback(scale)),
        ..Default::default()
    };
    let mut headers: Vec<GroupHit> = Vec::new();

    // 第一批：分出组头/顶部计数，其余当作"菜名候选"先收下
    let mut cands: Vec<(String, f32, f32)> = Vec::new(); // (text, cx, y)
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
        if !is_name_like(&text) {
            continue;
        }
        cands.push((text, line.x as f32 + line.w as f32 / 2.0, line.y as f32));
    }

    headers.sort_by(|a, b| a.header_y.partial_cmp(&b.header_y).unwrap());
    out.groups = headers.clone();

    // 归属：每道菜归到它上方最近的组头
    let mut owned: Vec<(String, f32, f32, f32, String)> = Vec::new(); // group, cx, y, off, text
    for (text, cx, y) in cands {
        if let Some(g) = headers
            .iter()
            .rev()
            .find(|g| y > g.header_y + 20.0 * scale)
        {
            owned.push((g.name.clone(), cx, y, y - g.header_y, text));
        }
    }

    // 几何：首帧拟合，后续帧沿用（同一次扫描里窗口尺寸不变）
    if hint.is_none() && owned.len() >= 6 {
        let xs: Vec<f32> = owned.iter().map(|o| o.1).collect();
        let offs: Vec<f32> = owned.iter().map(|o| o.3).collect();
        let mut g = Geometry::fallback(scale);
        if let Some((p, ph)) = fit_lattice(&xs, COL_PITCH * scale) {
            g.col_pitch = p;
            g.col0 = snap_phase(ph, p, COL_FIRST * scale);
            g.fits += 1;
        }
        if let Some((p, ph)) = fit_lattice(&offs, ROW_PITCH * scale) {
            g.row_pitch = p;
            g.row0 = snap_phase(ph, p, ROW_FROM_HEADER * scale);
            g.fits += 1;
        }
        if g.fits < 2 {
            out.geom_note = Some("名称行太少，网格几何沿用参考值".into());
        }
        out.geom = g;
    }

    // 列数：只统计"落在格点上"的样本，且需要一个以上的格子支撑，
    // 免得个别误识别把列数撑大（列数一错，row*cols+col 的序号全歪）
    let mut support = [0u8; 16];
    for o in &owned {
        let ci = out.geom.col_idx(o.1);
        if !ci.is_finite() || ci < 0.0 {
            continue;
        }
        let i = ci as usize;
        if i < support.len() && out.geom.col_residual(o.1) < 0.30 {
            support[i] = support[i].saturating_add(1);
        }
    }
    let mut cols = COLS.max(1);
    for (i, n) in support.iter().enumerate() {
        if *n >= 3 && i + 1 > cols {
            cols = i + 1;
        }
    }
    out.geom.cols = cols.min(12);

    // 落格
    for (group, cx, y, off, text) in owned {
        let ci = out.geom.col_idx(cx);
        if !ci.is_finite() || ci < -0.4 || ci > (out.geom.cols as f32 - 0.5) {
            continue;
        }
        // 必须真的贴在格点上，否则是噪声
        if out.geom.col_residual(cx) > 0.30 || out.geom.row_residual(off) > 0.30 {
            continue;
        }
        let ri = out.geom.row_idx(off);
        if !ri.is_finite() || ri < -0.4 || ri > 400.0 {
            continue;
        }
        out.cells.push(CellHit {
            group,
            col: ci as usize,
            row: ri as usize,
            y,
            cx,
            sat: 0.0,
            sat_shadow: 0.0,
            name: Some(text),
        });
    }

    // 采样：盘子核心区与底部影子区
    for cell in out.cells.iter_mut() {
        let half = 55.0 * scale;
        let top = cell.y - 165.0 * scale;
        let bot = cell.y - 60.0 * scale;
        cell.sat = box_sat(px, w, h, cell.cx - half, top, cell.cx + half, bot);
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
