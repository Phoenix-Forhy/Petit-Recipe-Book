fn main() {
    let g = petit_recipe_book::win::find_game().expect("没找到游戏");
    petit_recipe_book::win::focus(g.hwnd);
    petit_recipe_book::win::sleep_ms(500);
    println!("focused: {} foreground={}", g.title, petit_recipe_book::win::foreground_is(g.hwnd));
}
