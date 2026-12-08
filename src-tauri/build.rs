//! 构建辅助：wry 在非 MSVC 工具链下按动态方式链接 WebView2Loader.dll，
//! 这里把它复制到可执行文件旁边，省得用户手动摆放。

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=PRB_WEBVIEW2_LOADER");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // MSVC 下 webview2-com-sys 用静态 loader，不需要外部 DLL
        return;
    }

    let Ok(out_dir) = std::env::var("OUT_DIR") else {
        return;
    };
    // OUT_DIR 形如 target/<profile>/build/<pkg>-<hash>/out，向上找到 build 目录再取父级
    let Some(profile_dir) = profile_dir_of(Path::new(&out_dir)) else {
        return;
    };
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => "x64",
        Ok("x86") => "x86",
        Ok("aarch64") => "arm64",
        _ => "x64",
    };

    match find_loader(arch) {
        Some(src) => {
            let dst = profile_dir.join("WebView2Loader.dll");
            if std::fs::copy(&src, &dst).is_ok() {
                println!(
                    "cargo:warning=WebView2Loader.dll 已复制到 {}",
                    dst.display()
                );
            } else {
                println!("cargo:warning=复制 WebView2Loader.dll 失败：{}", src.display());
            }
        }
        None => println!(
            "cargo:warning=找不到 WebView2Loader.dll（{arch}），运行时会提示缺少该 DLL；可用 PRB_WEBVIEW2_LOADER 指定路径"
        ),
    }
}

fn profile_dir_of(out_dir: &Path) -> Option<PathBuf> {
    let mut cur = out_dir.to_path_buf();
    loop {
        if cur.file_name().map(|n| n == "build").unwrap_or(false) {
            return cur.parent().map(Path::to_path_buf);
        }
        cur = cur.parent()?.to_path_buf();
    }
}

fn find_loader(arch: &str) -> Option<PathBuf> {
    if let Ok(p) = std::env::var("PRB_WEBVIEW2_LOADER") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }

    // 1) cargo 缓存里的 webview2-com-sys（最可靠，随依赖一起下载）
    let cargo_home = std::env::var("CARGO_HOME")
        .map(PathBuf::from)
        .ok()
        .or_else(|| {
            std::env::var("USERPROFILE")
                .ok()
                .map(|h| PathBuf::from(h).join(".cargo"))
        });
    if let Some(home) = cargo_home {
        let reg = home.join("registry").join("src");
        if let Ok(mirrors) = std::fs::read_dir(&reg) {
            for m in mirrors.flatten() {
                if let Ok(crates) = std::fs::read_dir(m.path()) {
                    for c in crates.flatten() {
                        if c.file_name().to_string_lossy().starts_with("webview2-com-sys-") {
                            let p = c.path().join(arch).join("WebView2Loader.dll");
                            if p.is_file() {
                                return Some(p);
                            }
                        }
                    }
                }
            }
        }
    }

    // 2) 本机已安装的 WebView2 运行时
    for base in [
        "C:/Program Files (x86)/Microsoft/EdgeWebView/Application",
        "C:/Program Files/Microsoft/EdgeWebView/Application",
    ] {
        let Ok(rd) = std::fs::read_dir(base) else {
            continue;
        };
        let mut vers: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        vers.sort();
        vers.reverse();
        for v in vers {
            for sub in [format!("EBWebView/{arch}/WebView2Loader.dll"), format!("{arch}/WebView2Loader.dll")] {
                let p = v.join(sub);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}
