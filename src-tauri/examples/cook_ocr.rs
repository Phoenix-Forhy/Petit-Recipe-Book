//! 对一张图做 OCR，打印全部文本行；可指定裁剪区域（x y w h）并放大后识别。
//! 用法：cook_ocr.exe img.png [x y w h]

use std::path::Path;

use petit_recipe_book::ocr::Ocr;

fn main() {
    let mut a = std::env::args().skip(1);
    let path = a.next().expect("用法: cook_ocr img.png [x y w h]");
    let rest: Vec<i32> = a.map(|s| s.parse().unwrap_or(0)).collect();

    let mut target = path.clone();
    if rest.len() == 4 {
        let img = image::open(&path).expect("打不开图片").to_rgba8();
        let (w, h) = img.dimensions();
        let x = rest[0].max(0) as u32;
        let y = rest[1].max(0) as u32;
        let cw = (rest[2] as u32).min(w - x);
        let ch = (rest[3] as u32).min(h - y);
        let sub = image::imageops::crop_imm(&img, x, y, cw, ch).to_image();
        let big = image::imageops::resize(
            &sub,
            cw * 3,
            ch * 3,
            image::imageops::FilterType::CatmullRom,
        );
        target = path.replace(".png", "_crop.png");
        big.save(&target).unwrap();
        println!("裁剪 ({x},{y},{cw},{ch}) → {target} (放大3倍)");
    }

    #[cfg(windows)]
    let target = target.replace('/', "\\");
    let mut ocr = Ocr::spawn().expect("启动 OCR 失败");
    let lines = ocr.recognize(Path::new(&target)).expect("OCR 失败");
    println!("共 {} 行：", lines.len());
    for l in &lines {
        let scale = if rest.len() == 4 { "/3" } else { "" };
        println!(
            "  ({:>5},{:>5}) {:>4}x{:<4}{}  {}",
            l.x, l.y, l.w, l.h, scale, l.text
        );
    }
}
