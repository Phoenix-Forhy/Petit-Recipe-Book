//! 点击指定坐标后抓图，用于确认详情卡位置与遮挡情况。
//! 用法：cook_click.exe out.png x y [wait_ms]

use petit_recipe_book::win;

fn main() {
    let mut a = std::env::args().skip(1);
    let out = a.next().unwrap_or_else(|| "click.png".into());
    let x: i32 = a.next().and_then(|s| s.parse().ok()).unwrap_or(194);
    let y: i32 = a.next().and_then(|s| s.parse().ok()).unwrap_or(669);
    let wait: u64 = a.next().and_then(|s| s.parse().ok()).unwrap_or(500);

    let g = win::find_game().expect("没找到游戏窗口");
    let area = win::client_box(g.hwnd).expect("取客户区失败");

    win::focus(g.hwnd);
    win::sleep_ms(260);
    println!("点击客户区内 ({x}, {y}) → 屏幕 ({}, {})", area.x + x, area.y + y);
    win::click_at(area.x + x, area.y + y);
    win::sleep_ms(wait);

    let (px, w, h) = win::capture(g.hwnd).expect("抓图失败");
    image::save_buffer(&out, &px, w as u32, h as u32, image::ColorType::Rgba8).unwrap();
    let img = image::RgbaImage::from_raw(w as u32, h as u32, px).unwrap();
    let tw = 1080u32;
    let th = (h as f32 * tw as f32 / w as f32).round() as u32;
    let small = image::imageops::resize(&img, tw, th, image::imageops::FilterType::CatmullRom);
    let sp = out.replace(".png", "_small.png");
    small.save(&sp).unwrap();
    println!("saved {out} / {sp}");
}
