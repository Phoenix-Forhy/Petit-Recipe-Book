//! 导出文件：把前端生成的 CSV/JSON 内容写到用户设置的目录，
//! 不再依赖 WebView2 的 a[download] 下载过程（该过程在本应用里会弹出纯白无响应的原生窗口）。
//!
//! 目录配置存在 data_dir/export_dir.txt；未设置时用 data_dir 本身作为默认导出目录。
//! 选目录用系统原生 IFileDialog（在独立 STA 线程运行，避免阻塞 UI 事件循环）。

use std::path::PathBuf;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;

use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    IFileDialog, IShellItem, FILEOPENDIALOGOPTIONS, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
    FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};
use windows::core::GUID;

/// CLSID_FileOpenDialog = DC0C2640-141F-4725-849F-2C76917C9785
const CLSID_FILE_OPEN_DIALOG: GUID =
    GUID::from_values(0xDC0C2640, 0x141F, 0x4725, [0x84, 0x9F, 0x2C, 0x76, 0x91, 0x7C, 0x97, 0x85]);

/// 与 main.rs 的 data_dir() 一致：%APPDATA%/PetitRecipeBook。
fn data_dir() -> PathBuf {
    let base = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    let dir = base.join("PetitRecipeBook");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn config_path() -> PathBuf {
    data_dir().join("export_dir.txt")
}

/// 安装目录（exe 所在目录）。导出文件默认落在这里，不放 C 盘的 APPDATA。
fn install_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(data_dir)
}

/// 读取导出目录：优先用户设置，否则默认「安装目录/导出」。
pub fn export_dir() -> PathBuf {
    let configured = std::fs::read_to_string(config_path())
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let dir = configured
        .map(PathBuf::from)
        .unwrap_or_else(|| install_dir().join("导出"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// 设置导出目录（校验可写后写入配置）。
pub fn set_export_dir(path: &str) -> Result<String, String> {
    let p = PathBuf::from(path);
    if p.as_os_str().is_empty() {
        return Err("目录不能为空".into());
    }
    std::fs::create_dir_all(&p).map_err(|e| format!("无法创建目录：{e}"))?;
    // 验证可写
    let probe = p.join(".prb_write_test");
    std::fs::write(&probe, b"").map_err(|e| format!("目录不可写：{e}"))?;
    let _ = std::fs::remove_file(&probe);
    std::fs::write(config_path(), p.to_string_lossy().as_bytes())
        .map_err(|e| format!("保存设置失败：{e}"))?;
    Ok(p.to_string_lossy().to_string())
}

/// 把内容写入导出目录，返回完整文件路径。文件名只取 basename，防止路径穿越。
pub fn save_file(name: &str, content: &str) -> Result<String, String> {
    let base = PathBuf::from(name)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "export.txt".into());
    let dir = export_dir();
    let path = dir.join(&base);
    std::fs::write(&path, content.as_bytes())
        .map_err(|e| format!("写入失败：{e}"))?;
    Ok(path.to_string_lossy().to_string())
}

/// 在系统资源管理器中打开导出目录。
pub fn open_export_dir() -> Result<(), String> {
    let dir = export_dir();
    std::process::Command::new("explorer")
        .arg(&dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("打开文件夹失败：{e}"))
}

/// 弹出原生「选择文件夹」对话框，返回选中路径；用户取消时返回 Ok(None)。
/// 在独立 STA 线程运行：IFileDialog 要求单线程套间，且模态 Show 需要自己的消息循环。
pub fn pick_dir() -> Result<Option<String>, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = (|| -> Result<Option<String>, String> {
            unsafe {
                // S_FALSE(1) 表示该线程已初始化过，同样可用；忽略返回码即可。
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

                let dialog: IFileDialog = CoCreateInstance(
                    &CLSID_FILE_OPEN_DIALOG,
                    None,
                    CLSCTX_ALL,
                )
                .map_err(|e| format!("创建对话框失败：{e:?}"))?;

                let opts = FILEOPENDIALOGOPTIONS(
                    FOS_PICKFOLDERS.0 | FOS_FORCEFILESYSTEM.0 | FOS_PATHMUSTEXIST.0,
                );
                dialog
                    .SetOptions(opts)
                    .map_err(|e| format!("设置对话框选项失败：{e:?}"))?;

                // Show 传空父窗口：独立线程无法安全使用主窗口 hwnd，弹在屏幕中央即可。
                match dialog.Show(None) {
                    Ok(()) => {}
                    Err(_) => return Ok(None), // 用户取消
                }

                let item: IShellItem = dialog
                    .GetResult()
                    .map_err(|e| format!("获取选择结果失败：{e:?}"))?;
                let pwstr = item
                    .GetDisplayName(SIGDN_FILESYSPATH)
                    .map_err(|e| format!("获取路径失败：{e:?}"))?;

                // PWSTR = *mut u16，手动读取宽字符串
                let mut len = 0usize;
                while *pwstr.0.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(pwstr.0, len);
                let path = OsString::from_wide(slice).to_string_lossy().to_string();
                CoTaskMemFree(Some(pwstr.0 as *const core::ffi::c_void));

                Ok(if path.is_empty() { None } else { Some(path) })
            }
        })();
        let _ = tx.send(result);
    });

    rx.recv()
        .map_err(|e| format!("对话框线程异常退出：{e}"))?
}
