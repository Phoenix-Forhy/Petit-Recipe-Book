//! 离线算法试验台：用一张截图 + 一份 OCR JSON 验证分区与三态判定。
//! cargo run --example vision_lab -- shot.png shot.json
use petit_recipe_book::vision::{self, Line};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let img = args.get(1).expect("需要图片路径");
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

    let img = image::open(img).expect("打开图片失败").to_rgba8();
    let (w, h) = (img.width() as i32, img.height() as i32);
    let a = vision::analyze(img.as_raw(), w, h, &lines);

    println!("scale = {:.3}  top = {:?}", a.scale, a.top);
    for g in &a.groups {
        println!("组 {}  {}/{}  header_y={:.0}", g.name, g.unlocked, g.total, g.header_y);
        let mut cells: Vec<_> = a.cells.iter().filter(|c| c.group == g.name).collect();
        cells.sort_by(|x, y| x.y.partial_cmp(&y.y).unwrap().then(x.col.cmp(&y.col)));
        for c in &cells {
            println!(
                "   col={} y={:.0} sat={:.3} shadow={:.3} name={}",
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
