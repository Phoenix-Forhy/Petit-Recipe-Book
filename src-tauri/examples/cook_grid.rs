//! 分析烹饪界面的网格几何：列边界、行边界、卡片块，并采样「待掌握」标签颜色。
//! 用法：cook_grid.exe shot.png

use image::GenericImageView;

fn luma(p: &image::Rgba<u8>) -> f32 {
    0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32
}

fn main() {
    let path = std::env::args().nth(1).expect("用法: cook_grid shot.png");
    let img = image::open(&path).expect("打不开图片").to_rgba8();
    let (w, h) = img.dimensions();
    println!("尺寸 {w}x{h}  scale(宽/1080)={:.4}", w as f32 / 1080.0);

    // 只分析左侧网格区域：顶部横幅之下，底部按钮之上
    let y0 = (h as f32 * 0.145) as u32;
    let y1 = (h as f32 * 0.95) as u32;
    let xmax = (w as f32 * 0.40) as u32;
    println!("ROI x 0..{xmax}  y {y0}..{y1}");

    // ---- 列投影：亮像素比例 ----
    let rows = (y1 - y0) as f32;
    let mut col = vec![0u32; xmax as usize];
    for y in y0..y1 {
        for x in 0..xmax {
            if luma(img.get_pixel(x, y)) > 145.0 {
                col[x as usize] += 1;
            }
        }
    }
    let mut segs: Vec<(u32, u32)> = Vec::new();
    let mut start: Option<u32> = None;
    for x in 0..xmax {
        let ok = col[x as usize] as f32 / rows > 0.50;
        match (ok, start) {
            (true, None) => start = Some(x),
            (false, Some(s)) => {
                if x - s > 60 {
                    segs.push((s, x - 1));
                }
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        segs.push((s, xmax - 1));
    }
    println!("\n列亮段(>50% 高度亮): {:?}", segs);
    for (i, (a, b)) in segs.iter().enumerate() {
        println!("  列{i}: x {a}..{b} 宽 {}  中心 {}", b - a + 1, (a + b) / 2);
    }

    // ---- 行投影：在第一条列亮段范围内统计 ----
    if let Some((ca, cb)) = segs.first().copied() {
        let mut row = vec![0u32; h as usize];
        for y in 0..h {
            for x in ca..=cb {
                if luma(img.get_pixel(x, y)) > 145.0 {
                    row[y as usize] += 1;
                }
            }
        }
        let width = (cb - ca + 1) as f32;
        let mut rs: Vec<(u32, u32)> = Vec::new();
        let mut s: Option<u32> = None;
        for y in 0..h {
            let ok = row[y as usize] as f32 / width > 0.50;
            match (ok, s) {
                (true, None) => s = Some(y),
                (false, Some(a)) => {
                    if y - a > 60 {
                        rs.push((a, y - 1));
                    }
                    s = None;
                }
                _ => {}
            }
        }
        if let Some(a) = s {
            rs.push((a, h - 1));
        }
        println!("\n行亮段(第一列内): {:?}", rs);
        for (i, (a, b)) in rs.iter().enumerate() {
            println!("  行{i}: y {a}..{b} 高 {} 中心 {}", b - a + 1, (a + b) / 2);
        }
    }

    // ---- 采样每个卡片底部区域：找「待掌握」标签的青色 ----
    if segs.len() < 2 {
        return;
    }
    let mut rs_all: Vec<(u32, u32)> = Vec::new();
    {
        let (ca, cb) = segs[0];
        let mut row = vec![0u32; h as usize];
        for y in 0..h {
            for x in ca..=cb {
                if luma(img.get_pixel(x, y)) > 145.0 {
                    row[y as usize] += 1;
                }
            }
        }
        let width = (cb - ca + 1) as f32;
        let mut s: Option<u32> = None;
        for y in 0..h {
            let ok = row[y as usize] as f32 / width > 0.50;
            match (ok, s) {
                (true, None) => s = Some(y),
                (false, Some(a)) => {
                    if y - a > 60 {
                        rs_all.push((a, y - 1));
                    }
                    s = None;
                }
                _ => {}
            }
        }
        if let Some(a) = s {
            rs_all.push((a, h - 1));
        }
        rs_all.retain(|(a, b)| *a > 150);
    }
    let col_pitch = (segs[1].0 as i64 - segs[0].0 as i64) as f32;
    let col0 = segs[0].0 as f32;
    let cw = (segs[0].1 - segs[0].0 + 1) as f32;

    println!("\n=== 每格底部标签区采样（青色判据） ===");
    for (ri, (ry0, ry1)) in rs_all.iter().enumerate() {
        for ci in 0..3usize {
            let x0 = col0 + ci as f32 * col_pitch;
            let x1 = x0 + cw;
            // 「待掌握」标签贴在卡片下边缘之外，不在卡片内部
            let y0b = *ry1 as f32 + 2.0;
            let y1b = *ry1 as f32 + 58.0;
            let mut n = 0u32;
            let mut tot = 0u32;
            let (mut rs_, mut gs_, mut bs_) = (0u64, 0u64, 0u64);
            for y in (y0b as u32)..(y1b as u32).min(h) {
                for x in (x0 as u32)..(x1 as u32).min(w) {
                    if (x as f32) > x0 + cw * 0.72 {
                        continue;
                    }
                    let p = img.get_pixel(x, y);
                    let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
                    tot += 1;
                    rs_ += p[0] as u64;
                    gs_ += p[1] as u64;
                    bs_ += p[2] as u64;
                    let mx = r.max(g).max(b);
                    let mn = r.min(g).min(b);
                    let sat = if mx > 1.0 { (mx - mn) / mx } else { 0.0 };
                    if g > 110.0 && b > 95.0 && r < g - 45.0 && sat > 0.30 {
                        n += 1;
                    }
                }
            }
            let pct = 100.0 * n as f32 / tot.max(1) as f32;
            println!(
                "  行{ri} 列{ci}  卡片底 y={ry1}  青占比 {pct:>5.1}%  均值 ({},{},{})",
                rs_ / tot.max(1) as u64,
                gs_ / tot.max(1) as u64,
                bs_ / tot.max(1) as u64
            );
        }
    }

    // ---- 逐卡片找「青色像素」的实际包围盒，确认标签到底在哪 ----
    println!("\n=== 每格青色像素包围盒（整卡扫描）===");
    for (ri, (ry0, ry1)) in rs_all.iter().enumerate() {
        for ci in 0..3usize {
            let x0 = (col0 + ci as f32 * col_pitch) as u32;
            let x1 = (x0 as f32 + cw) as u32;
            let (mut n, mut minx, mut maxx, mut miny, mut maxy) =
                (0u32, u32::MAX, 0u32, u32::MAX, 0u32);
            for y in *ry0..=*ry1 {
                for x in x0..x1.min(w) {
                    let p = img.get_pixel(x, y);
                    let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
                    let mx = r.max(g).max(b);
                    let mn = r.min(g).min(b);
                    let sat = if mx > 1.0 { (mx - mn) / mx } else { 0.0 };
                    if g > 110.0 && b > 95.0 && r < g - 45.0 && sat > 0.30 {
                        n += 1;
                        if x < minx {
                            minx = x;
                        }
                        if x > maxx {
                            maxx = x;
                        }
                        if y < miny {
                            miny = y;
                        }
                        if y > maxy {
                            maxy = y;
                        }
                    }
                }
            }
            if n > 50 {
                println!(
                    "  行{ri} 列{ci}  {n} 像素  x {minx}..{maxx}  y {miny}..{maxy}  (卡片 x {x0}..{x1} y {ry0}..{ry1})"
                );
            } else {
                println!("  行{ri} 列{ci}  无线程({n})");
            }
        }
    }

    // ---- 裁出指定卡片放大存盘，肉眼确认样式 ----
    let pick_row: usize = std::env::args()
        .nth(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let pick_col: usize = std::env::args()
        .nth(3)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if pick_row < rs_all.len() && pick_col < 3 {
        let out = path.replace(".png", "_card.png");
        let cx0 = (col0 + pick_col as f32 * col_pitch) as u32;
        let cy0 = rs_all[pick_row].0;
        let cx1 = (cx0 as f32 + cw) as u32;
        let cy1 = rs_all[pick_row].1;
        let sub = image::imageops::crop_imm(&img, cx0, cy0, cx1 - cx0, cy1 - cy0).to_image();
        let big = image::imageops::resize(
            &sub,
            (cx1 - cx0) * 3,
            (cy1 - cy0) * 3,
            image::imageops::FilterType::CatmullRom,
        );
        big.save(&out).expect("存卡片图失败");
        println!("\n裁出 行{pick_row} 列{pick_col} 卡片: {out}");
    }
}
