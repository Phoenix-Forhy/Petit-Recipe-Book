//! 抓一帧烹饪/游戏画面存盘，用于校准像素坐标。
//! 用法：cook_shot.exe out.png

use petit_recipe_book::win;

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "cook.png".to_string());

    let g = match win::find_game() {
        Some(g) => g,
        None => {
            eprintln!("没找到游戏窗口");
            std::process::exit(1);
        }
    };
    let area = match win::client_box(g.hwnd) {
        Some(a) => a,
        None => {
            eprintln!("取客户区失败");
            std::process::exit(1);
        }
    };
    let (px, w, h) = match win::capture(g.hwnd) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("抓图失败: {e}");
            std::process::exit(1);
        }
    };

    println!("窗口: {} ({})", g.title, g.exe);
    println!("客户区: {w}x{h} @ ({}, {})", area.x, area.y);
    println!("scale(按 1080 宽): {:.4}", w as f32 / 1080.0);
    println!("前台: {}", win::foreground_is(g.hwnd));

    image::save_buffer(&out, &px, w as u32, h as u32, image::ColorType::Rgba8)
        .expect("存图失败");
    println!("saved {out}");

    // 另存一张 1080 宽的缩略图：原图 4MB 太大，看图工具消化不了
    let img = image::RgbaImage::from_raw(w as u32, h as u32, px).expect("像素尺寸不符");
    let tw = 1080u32;
    let th = (h as f32 * tw as f32 / w as f32).round() as u32;
    let small = image::imageops::resize(&img, tw, th, image::imageops::FilterType::CatmullRom);
    let small_path = out.replace(".png", "_small.png");
    small.save(&small_path).expect("存缩略图失败");
    println!("saved {small_path} ({tw}x{th})");
}
