//! 分析顶部橙色横幅内深色分类图标的 x 位置。
//! 用法：cook_top.exe shot.png

fn main() {
    let path = std::env::args().nth(1).expect("用法: cook_top shot.png");
    let img = image::open(&path).expect("打不开图片").to_rgba8();
    let (w, h) = img.dimensions();
    let y0 = (h as f32 * 0.012) as u32;
    let y1 = (h as f32 * 0.125) as u32;
    let xmax = (w as f32 * 0.42) as u32;
    println!("尺寸 {w}x{h}  横幅 ROI x 0..{xmax} y {y0}..{y1}");

    let mut dark = vec![0u32; xmax as usize];
    for y in y0..y1 {
        for x in 0..xmax {
            let p = img.get_pixel(x, y);
            let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
            let luma = 0.299 * r + 0.587 * g + 0.114 * b;
            // 深色图标（棕黑剪影），排除白色/浅色
            if luma < 105.0 {
                dark[x as usize] += 1;
            }
        }
    }

    let need = ((y1 - y0) as f32 * 0.28) as u32;
    let mut segs: Vec<(u32, u32)> = Vec::new();
    let mut s: Option<u32> = None;
    for x in 0..xmax {
        let ok = dark[x as usize] >= need;
        match (ok, s) {
            (true, None) => s = Some(x),
            (false, Some(a)) => {
                segs.push((a, x - 1));
                s = None;
            }
            _ => {}
        }
    }
    if let Some(a) = s {
        segs.push((a, xmax - 1));
    }
    println!("深色段（缩略图 x / 原图 x / 宽 / 峰值高度）:");
    for (a, b) in segs {
        if b - a < 12 {
            continue;
        }
        let peak = (a..=b).map(|x| dark[x as usize]).max().unwrap_or(0);
        let lx = |v: u32| v as f32 * 1080.0 / w as f32;
        println!(
            "  缩 {:>5.0}..{:<5.0}  原 {a:>4}..{b:<4}  宽 {:>3}  峰值 {peak}",
            lx(a),
            lx(b),
            b - a + 1
        );
    }
}
