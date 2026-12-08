//! 离线算法试验台。
//!
//! 两种用法：
//!   cargo run --example vision_lab -- --synth          合成场景自检（不需要游戏截图）
//!   cargo run --example vision_lab -- shot.png shot.json   用真实截图 + OCR JSON 验版面
use petit_recipe_book::vision::{self, Geometry, Line};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|s| s.as_str()) == Some("--synth") {
        let mut ok = true;
        for s in [0.8f32, 1.0, 1.25, 1.3333, 1.5] {
            ok &= synth(s);
        }
        // 21:9 超宽屏：UI 按高度适配，实际间距远小于"按宽度等比"的期望
        ok &= synth_with(3440, 2400, 1440.0 / 1080.0, &STD, "超宽 3440");
        // 面板按像素固定、网格另一套间距（完全不按比例的情况）
        let fixed = Lay {
            col_first: 300.0,
            col_pitch: 250.0,
            row_from_header: 300.0,
            row_pitch: 260.0,
        };
        ok &= synth_with(2560, 2400, 1.0, &fixed, "固定像素");
        println!("\n{}", if ok { "全部通过" } else { "有失败项" });
        std::process::exit(if ok { 0 } else { 1 });
    }

    let img_path = args.get(1).expect("需要图片路径（或 --synth）");
    let json = args.get(2).expect("需要 OCR JSON 路径");

    let raw = std::fs::read_to_string(json).expect("读 OCR JSON 失败");
    let v: serde_json::Value = serde_json::from_str(&raw).expect("JSON 解析失败");
    let mut lines = Vec::new();
    if let Some(arr) = v["lines"].as_array() {
        for it in arr {
            lines.push(Line {
                text: it["text"].as_str().unwrap_or("").to_string(),
                x: it["x"].as_i64().unwrap_or(0) as i32,
                y: it["y"].as_i64().unwrap_or(0) as i32,
                w: it["w"].as_i64().unwrap_or(0) as i32,
                h: it["h"].as_i64().unwrap_or(0) as i32,
            });
        }
    }

    let img = image::open(img_path).expect("打开图片失败").to_rgba8();
    let (w, h) = (img.width() as i32, img.height() as i32);
    let a = vision::analyze(img.as_raw(), w, h, &lines, None);

    println!("scale = {:.3}  top = {:?}", a.scale, a.top);
    print_geom(&a.geom);
    for g in &a.groups {
        println!("\n组 {}  {}/{}  header_y={:.0}", g.name, g.unlocked, g.total, g.header_y);
        let mut cells: Vec<_> = a.cells.iter().filter(|c| c.group == g.name).collect();
        cells.sort_by(|x, y| x.row.cmp(&y.row).then(x.col.cmp(&y.col)));
        for c in &cells {
            println!(
                "   r{}c{}  y={:.0} sat={:.3} shadow={:.3} name={}",
                c.row,
                c.col,
                c.y,
                c.sat,
                c.sat_shadow,
                c.name.clone().unwrap_or_else(|| "?".into())
            );
        }
        println!("   本帧格子数 = {}", cells.len());
    }
}

fn print_geom(g: &Geometry) {
    println!(
        "几何：列距 {:.2}（参考 {:.2}） 列0 {:.1}（参考 {:.1}） 列数 {} / 行距 {:.2}（参考 {:.2}） 行0 {:.1}（参考 {:.1}） 拟合维度 {}",
        g.col_pitch,
        vision::COL_PITCH * g.scale,
        g.col0,
        vision::COL_FIRST * g.scale,
        g.cols,
        g.row_pitch,
        vision::ROW_PITCH * g.scale,
        g.row0,
        vision::ROW_FROM_HEADER * g.scale,
        g.fits
    );
}

/// 一套网格布局参数（像素）
struct Lay {
    col_first: f32,
    col_pitch: f32,
    row_from_header: f32,
    row_pitch: f32,
}

const STD: Lay = Lay {
    col_first: vision::COL_FIRST,
    col_pitch: vision::COL_PITCH,
    row_from_header: vision::ROW_FROM_HEADER,
    row_pitch: vision::ROW_PITCH,
};

/// 按给定布局造一个"假图鉴"：组头 + 若干行格子，部分格子故意不给名字（模拟未知菜）。
/// 校验点：每道菜落到的 (组, 行, 列) 必须与造它时一致。
fn synth_with(w: i32, h: i32, k: f32, lay: &Lay, label: &str) -> bool {
    let px = vec![30u8; (w * h * 4) as usize];
    let mut lines: Vec<Line> = Vec::new();

    let text_line = |lines: &mut Vec<Line>, text: &str, cx: f32, y: f32| {
        let lw = (text.chars().count() as f32 * 22.0 * k) as i32;
        lines.push(Line {
            text: text.to_string(),
            x: (cx - lw as f32 / 2.0) as i32,
            y: y as i32,
            w: lw,
            h: (30.0 * k) as i32,
        });
    };

    // 顶部总计数
    text_line(&mut lines, "67/157", w as f32 * 0.5, 30.0 * k);

    // (组名, 已解锁, 总数, 组头 y, 每行名称数)
    // 注意组头要避开顶部 10%，否则会被当成总计数
    let groups: [(&str, u32, u32, f32, [usize; 3]); 2] = [
        ("炒菜", 4, 9, 260.0, [6, 3, 0]),
        ("炖菜", 5, 14, 1180.0, [6, 6, 2]),
    ];

    let mut expect: Vec<(String, usize, usize)> = Vec::new();
    for (name, unlocked, total, hy, rows) in groups.iter() {
        text_line(
            &mut lines,
            &format!("{name} {unlocked}/{total}"),
            340.0 * k,
            hy * k,
        );
        for (r, n) in rows.iter().enumerate() {
            for c in 0..*n {
                // 造一点抖动，模拟 OCR 框不居中
                let jx = ((r * 7 + c * 3) % 5) as f32 - 2.0;
                let jy = ((r * 5 + c * 2) % 3) as f32 - 1.0;
                let cx = (lay.col_first + lay.col_pitch * c as f32) * k + jx;
                let y = (hy + lay.row_from_header + lay.row_pitch * r as f32) * k + jy;
                text_line(&mut lines, &format!("菜{r}{c}"), cx, y);
                expect.push((name.to_string(), r, c));
            }
        }
    }

    // 噪声：真实截图里 OCR 会在图标/边框/界面角标上吐出这些串。
    // 它们曾经把列数撑到 7，进而让 row*cols+col 越界、把正常格子丢掉。
    for (t, fx, fy) in [
        ("」0@@B]27", 0.985f32, 600.0f32),
        ("00 0 一", 0.62, 1034.0),
        ("95ms", 0.02, 200.0),
        ("菜肴收集度", 0.05, 300.0),
    ] {
        let tw = (t.chars().count() as f32 * 20.0 * k) as i32;
        lines.push(Line {
            text: t.to_string(),
            x: (w as f32 * fx) as i32,
            y: (fy * k) as i32,
            w: tw,
            h: (26.0 * k) as i32,
        });
    }

    let a = vision::analyze(&px, w, h, &lines, None);
    let mut bad = 0usize;
    for (g, r, c) in &expect {
        let hit = a
            .cells
            .iter()
            .any(|h| &h.group == g && h.row == *r && h.col == *c);
        if !hit {
            bad += 1;
            println!("  ✗ 缺格 {g} r{r}c{c}");
        }
    }
    let extra = a.cells.len().saturating_sub(expect.len());
    let cols_ok = a.geom.cols == 6;
    let pitch_ok = (a.geom.col_pitch - lay.col_pitch * k).abs() < 2.5
        && (a.geom.row_pitch - lay.row_pitch * k).abs() < 2.5;

    let pass = bad == 0 && extra == 0 && cols_ok && pitch_ok;
    println!(
        "{label:<10} {}  格子 {}/{} 多出 {} 列数 {} 拟合列距 {:.1}/{:.1} 行距 {:.1}/{:.1}",
        if pass { "✓" } else { "✗" },
        a.cells.len() - extra,
        expect.len(),
        extra,
        a.geom.cols,
        a.geom.col_pitch,
        lay.col_pitch * k,
        a.geom.row_pitch,
        lay.row_pitch * k
    );
    if !pass {
        print_geom(&a.geom);
    }
    pass
}

fn synth(scale: f32) -> bool {
    let w = (1920.0 * scale) as i32;
    let h = (2400.0 * scale) as i32;
    synth_with(w, h, scale, &STD, &format!("等比 {scale:.2}"))
}
