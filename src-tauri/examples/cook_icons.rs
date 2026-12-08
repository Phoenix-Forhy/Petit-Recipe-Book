//! 枚举横幅上的候选点击位置，输出每次点击后横幅区域的像素指纹，
//! 用于找出哪些 x 是有效的分类切换图标（指纹变化 = 切了分类）。
//! 用法：cook_icons.exe

use petit_recipe_book::win;

fn banner_hash(px: &[u8], w: i32, h: i32) -> u64 {
    let y0 = (h as f32 * 0.012) as i32;
    let y1 = (h as f32 * 0.125) as i32;
    let x1 = (w as f32 * 0.42) as i32;
    let mut hash: u64 = 0xcbf29ce484222325;
    for y in y0..y1 {
        for x in 0..x1 {
            let i = ((y * w + x) * 4) as usize;
            if i + 2 >= px.len() {
                break;
            }
            for c in 0..3 {
                hash ^= px[i + c] as u64;
                hash = hash.wrapping_mul(0x100000001b3);
            }
        }
    }
    hash
}

fn main() {
    let g = win::find_game().expect("没找到游戏窗口");
    let area = win::client_box(g.hwnd).expect("取客户区失败");
    win::focus(g.hwnd);
    win::sleep_ms(300);

    let (px, w, h) = win::capture(g.hwnd).expect("抓图失败");
    let base = banner_hash(&px, w, h);
    println!("初始横幅指纹 {:016x}", base);

    let mut xs = Vec::new();
    let mut x = 180i32;
    while x <= 900 {
        xs.push(x);
        x += 55;
    }

    for x in xs {
        win::click_at(area.x + x, area.y + (h as f32 * 0.066) as i32);
        win::sleep_ms(420);
        let (p, w2, h2) = win::capture(g.hwnd).expect("抓图失败");
        let hh = banner_hash(&p, w2, h2);
        let mark = if hh == base { "同" } else { "★变" };
        println!("x={x:>4}  {:016x}  {mark}", hh);
    }
}
