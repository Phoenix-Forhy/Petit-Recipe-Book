//! 滚动游戏窗口列表区并抓图，用于找带「待掌握」横条的卡片。
//! 用法：scroll_shot.exe out.png [滚轮格数，负数向下]

use petit_recipe_book::win;

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "scroll.png".into());
    let steps: i32 = std::env::args()
        .nth(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(-6);

    let g = win::find_game().expect("没找到游戏窗口");
    let area = win::client_box(g.hwnd).expect("取客户区失败");
    win::focus(g.hwnd);
    win::sleep_ms(300);

    // 光标移到第一列列表区，滚轮才作用于菜品列表
    win::move_cursor(
        area.x + (200.0 * (area.w as f32 / 2560.0)).round() as i32,
        area.y + (area.h as f32 * 0.45).round() as i32,
    );
    win::sleep_ms(150);

    for _ in 0..steps.abs() {
        win::wheel(steps);
        win::sleep_ms(60);
    }
    win::sleep_ms(450);

    let (px, w, h) = win::capture(g.hwnd).expect("抓图失败");
    image::save_buffer(&out, &px, w as u32, h as u32, image::ColorType::Rgba8)
        .expect("存图失败");
    let img = image::RgbaImage::from_raw(w as u32, h as u32, px).expect("尺寸不符");
    let tw = 1080u32;
    let th = (h as f32 * tw as f32 / w as f32).round() as u32;
    let small = image::imageops::resize(&img, tw, th, image::imageops::FilterType::CatmullRom);
    let small_path = out.replace(".png", "_small.png");
    small.save(&small_path).expect("存缩略图失败");
    println!("saved {out} / {small_path} (滚动 {steps} 格)");
}
