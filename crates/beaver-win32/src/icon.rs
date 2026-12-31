use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, HICON, ICON_BIG, ICON_SMALL, IDI_APPLICATION, IMAGE_ICON, LR_SHARED,
    LoadIconW, LoadImageW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SendMessageW,
    WM_SETICON,
};
use windows::core::PCWSTR;

/// 内嵌到 EXE 资源段的整数图标 ID（与 `build.rs` 中的 `1 ICON ...` 及 GPUI 保持一致）
pub const APP_ICON_RESOURCE_ID: u16 = 1;

/// 按指定像素尺寸加载当前可执行文件内嵌的应用图标；若缺失则回退系统默认图标。
pub fn load_app_icon_sized(width: i32, height: i32) -> HICON {
    if let Ok(module) = unsafe { GetModuleHandleW(None) }
        && let Ok(handle) = unsafe {
            LoadImageW(
                Some(module.into()),
                PCWSTR(APP_ICON_RESOURCE_ID as usize as *const u16),
                IMAGE_ICON,
                width,
                height,
                LR_SHARED,
            )
        }
    {
        return HICON(handle.0);
    }

    unsafe { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() }
}

/// 加载大号窗口图标（用于 Alt+Tab / 任务栏缩略图）。
pub fn load_app_icon_big() -> HICON {
    let w = unsafe { GetSystemMetrics(SM_CXICON) }.max(32);
    let h = unsafe { GetSystemMetrics(SM_CYICON) }.max(32);
    load_app_icon_sized(w, h)
}

/// 加载小号窗口图标（用于标题栏与系统托盘）。
pub fn load_app_icon_small() -> HICON {
    let w = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
    let h = unsafe { GetSystemMetrics(SM_CYSMICON) }.max(16);
    load_app_icon_sized(w, h)
}

/// 为指定 Win32 窗口同时设置大号与小号图标（`WM_SETICON`）。
pub fn apply_window_icon(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let h = HWND(hwnd as *mut c_void);
    let big = load_app_icon_big();
    let small = load_app_icon_small();
    unsafe {
        if !big.is_invalid() {
            let _ = SendMessageW(
                h,
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(big.0 as isize)),
            );
        }
        if !small.is_invalid() {
            let _ = SendMessageW(
                h,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(small.0 as isize)),
            );
        }
    }
}
