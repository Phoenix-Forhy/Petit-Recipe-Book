//! 窗口视觉美化：DWM 圆角、Mica 背景、标题栏明暗。
//!
//! 只对主窗口调用；Win10 不支持的 attribute（如 SYSTEMBACKDROP_TYPE）会静默失败，
//! 不影响窗口正常使用。所有 API 都是 best-effort，失败仅记录、不 panic。

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tao::window::Window;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY_CURRENT_USER, KEY_READ,
};

// DWMWINDOWATTRIBUTE 常量（windows-sys 0.59 已含类型别名，直接用数值更省心）
const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWA_CAPTION_COLOR: u32 = 35;
const DWMWA_TEXT_COLOR: u32 = 36;
const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;

// DWM_WINDOW_CORNER_PREFERENCE: 0=默认 1=方 2=圆 3=小圆
const DWMWCP_ROUND: u32 = 2;
// DWM_SYSTEMBACKDROP_TYPE: 0=自动 1=无 2=Mica 3=Transient(旧Acrylic) 4=Acrylic
const DWMSBT_MAINWINDOW: u32 = 2; // Mica

fn hwnd_of(win: &Window) -> Option<HWND> {
    match win.window_handle().ok()?.as_ref() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as HWND),
        _ => None,
    }
}

unsafe fn set_attr(hwnd: HWND, attr: u32, value: i32) -> bool {
    // pvattribute 指向一个 BOOL/DWORD；cbattribute = 4
    DwmSetWindowAttribute(hwnd, attr, &value as *const i32 as *const core::ffi::c_void, 4) >= 0
}

/// COLORREF(0x00BBGGRR)：浅色标题栏用奶白、深色用深绿，与页面配色统一。
fn colors(dark: bool) -> (i32, i32) {
    if dark {
        (0x101A16, 0xE9E7D9) // 标题栏深绿 #161A10 / 文字浅米 #E9E7D9
    } else {
        (0xE8F1F4, 0x2C2A20) // 标题栏奶白 #F4F1E8 / 文字深灰 #2C2A20
    }
}

/// 应用一整套主题色（标题栏明暗 + 标题栏背景 + 标题文字色）。
fn apply_colors(hwnd: HWND, dark: bool) {
    let (caption, text) = colors(dark);
    unsafe {
        let _ = set_attr(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, if dark { 1 } else { 0 });
        let _ = set_attr(hwnd, DWMWA_CAPTION_COLOR, caption);
        let _ = set_attr(hwnd, DWMWA_TEXT_COLOR, text);
    }
}

/// 取窗口 hwnd 的原始地址（isize），供跨线程延迟重设用。
pub fn hwnd_raw(win: &Window) -> Option<isize> {
    hwnd_of(win).map(|h| h as isize)
}

/// 用原始 hwnd 设置全套视觉属性（供窗口显示后延迟重设用）。
/// hwnd 传 windows_sys HWND 的指针地址（isize）。
pub fn setup_raw(hwnd_raw: isize, dark: bool) {
    let hwnd = hwnd_raw as HWND;
    unsafe {
        let _ = set_attr(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND as i32);
        let _ = set_attr(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_MAINWINDOW as i32);
    }
    apply_colors(hwnd, dark);
}

/// 创建主窗口后调用一次：设置圆角 + Mica 背景 + 标题栏跟随系统明暗。
pub fn setup(win: &Window) {
    let Some(hwnd) = hwnd_of(win) else { return; };
    let dark = system_is_dark();
    setup_raw(hwnd as isize, dark);
}

/// 运行时切换标题栏明暗：前端设置项调用。
pub fn set_dark(win: &Window, dark: bool) {
    let Some(hwnd) = hwnd_of(win) else { return; };
    apply_colors(hwnd, dark);
}

/// 读系统当前的明暗偏好：注册表 HKCU\...\Personalize\AppsUseLightTheme。
/// 1=浅色 0=深色；读取失败时默认深色（与应用默认主题一致）。
pub fn system_is_dark() -> bool {
    unsafe {
        let mut key = std::ptr::null_mut();
        let path: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0"
            .encode_utf16().collect();
        if RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return true;
        }
        let name: Vec<u16> = "AppsUseLightTheme\0".encode_utf16().collect();
        let mut val: u32 = 1;
        let mut len = std::mem::size_of::<u32>() as u32;
        let rc = RegQueryValueExW(
            key, name.as_ptr(), std::ptr::null(), std::ptr::null_mut(),
            &mut val as *mut u32 as *mut u8, &mut len,
        );
        let _ = RegCloseKey(key);
        if rc == 0 { val == 0 } else { true }
    }
}
