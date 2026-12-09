//! 独立跑一次烹饪界面扫描，结果写 JSON，并在控制台打印摘要。
//! 用法：cook_run.exe [out.json] [only_denom]
//!   only_denom 传 32 表示只跑宴客（用于快速基准测试）。

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "cook_result.json".into());
    let only = std::env::args()
        .nth(2)
        .and_then(|s| s.parse::<u32>().ok());

    let cancel = Arc::new(AtomicBool::new(false));
    let cb = |p: petit_recipe_book::session::Progress| {
        if std::env::var("PRB_DEBUG").is_ok() {
            eprintln!("[{}] {}/{:?} {}", p.stage, p.frame, p.cells, p.note);
        }
    };
    let result = match only {
        Some(d) => petit_recipe_book::cook::run_only(cb, cancel, d),
        None => petit_recipe_book::cook::run(cb, cancel),
    };
    match result {
        Ok(r) => {
            println!(
                "扫描完成：{} 帧，{} 次点击，{} 次 OCR，耗时 {}ms",
                r.frames, r.clicks, r.ocr_calls, r.elapsed_ms
            );
            for c in &r.per_cat {
                println!(
                    "  {} (分母{}) 读到 {} 个 | 点击{} 重复位置{} 已掌握跳过{} 重复名字{}",
                    c.cat, c.denom, c.names, c.clicks, c.dup_clicks, c.learned_skips, c.dup_names
                );
            }
            println!("共 {} 个菜名：", r.names.len());
            for n in &r.names {
                println!("  {n}");
            }
            for w in &r.warnings {
                println!("⚠ {w}");
            }
            std::fs::write(&out, serde_json::to_string_pretty(&r).unwrap()).unwrap();
            println!("已写 {out}");
        }
        Err(e) => {
            eprintln!("扫描失败：{e}");
            std::process::exit(1);
        }
    }
}
