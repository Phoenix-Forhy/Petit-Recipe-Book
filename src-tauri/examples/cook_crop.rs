//! 通用裁剪放大工具。
//! 用法：cook_crop.exe img.png x y w h zoom out.png

fn main() {
    let mut a = std::env::args().skip(1);
    let src = a.next().expect("img");
    let x: u32 = a.next().unwrap().parse().unwrap();
    let y: u32 = a.next().unwrap().parse().unwrap();
    let cw: u32 = a.next().unwrap().parse().unwrap();
    let ch: u32 = a.next().unwrap().parse().unwrap();
    let zoom: u32 = a.next().unwrap_or("2".into()).parse().unwrap();
    let out = a.next().expect("out");
    let img = image::open(&src).expect("打不开").to_rgba8();
    let sub = image::imageops::crop_imm(&img, x, y, cw, ch).to_image();
    let big = image::imageops::resize(
        &sub,
        cw * zoom,
        ch * zoom,
        image::imageops::FilterType::CatmullRom,
    );
    big.save(&out).expect("存图失败");
    println!("saved {out} ({}x{})", cw * zoom, ch * zoom);
}
