use std::ffi::c_void;

use raw_window_handle::RawWindowHandle;
use tracing::info;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GWL_EXSTYLE, GWL_STYLE, GWLP_HWNDPARENT, GetAncestor, GetClientRect, GetCursorPos,
    GetWindowLongPtrW, GetWindowRect, HWND_NOTOPMOST, SW_HIDE, SW_SHOWNOACTIVATE,
    SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SetWindowLongPtrW, SetWindowPos, ShowWindowAsync, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WS_THICKFRAME, WindowFromPoint,
};

/// 屏幕物理像素矩形
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RectPx {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// 从 `raw_window_handle::RawWindowHandle` 提取 Win32 `HWND`
pub fn extract_hwnd_from_raw(raw: RawWindowHandle) -> Option<isize> {
    match raw {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

/// 计算指定窗口客户区在屏幕坐标系中的物理像素矩形
pub fn client_rect_in_screen(hwnd: isize) -> Option<RectPx> {
    let h = HWND(hwnd as *mut c_void);
    let mut rc = RECT::default();
    let mut pt = POINT::default();
    unsafe {
        GetClientRect(h, &mut rc).ok()?;
        if !ClientToScreen(h, &mut pt).as_bool() {
            return None;
        }
    }
    Some(RectPx {
        x: pt.x,
        y: pt.y,
        width: (rc.right - rc.left).max(1),
        height: (rc.bottom - rc.top).max(1),
    })
}

/// 获取当前鼠标指针在屏幕坐标系中的物理像素坐标
pub fn cursor_pos_screen() -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    unsafe {
        GetCursorPos(&mut pt).ok()?;
    }
    Some((pt.x, pt.y))
}

/// 获取指定窗口外框在屏幕坐标系中的物理像素矩形
pub fn window_rect_screen(hwnd: isize) -> Option<RectPx> {
    if hwnd == 0 {
        return None;
    }
    let h = HWND(hwnd as *mut c_void);
    let mut rc = RECT::default();
    unsafe {
        GetWindowRect(h, &mut rc).ok()?;
    }
    Some(RectPx {
        x: rc.left,
        y: rc.top,
        width: (rc.right - rc.left).max(1),
        height: (rc.bottom - rc.top).max(1),
    })
}

/// 判断物理鼠标左键当前是否处于按下状态
pub fn is_left_mouse_down() -> bool {
    unsafe { (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0 }
}

/// 判断当前屏幕鼠标是否位于指定宿主窗口（含 `libmpv` 子窗口）或 Overlay 窗口之上（未被其他软件遮挡）
pub fn is_cursor_over_window_tree(host_hwnd: isize, overlay_hwnd: isize) -> Option<(i32, i32)> {
    if host_hwnd == 0 {
        return None;
    }
    let (cx, cy) = cursor_pos_screen()?;
    let rect = window_rect_screen(host_hwnd)?;
    if cx < rect.x || cx >= rect.x + rect.width || cy < rect.y || cy >= rect.y + rect.height {
        return None;
    }
    let hit = unsafe { WindowFromPoint(POINT { x: cx, y: cy }) };
    if hit.0.is_null() {
        return None;
    }
    let root = unsafe { GetAncestor(hit, GA_ROOT) };
    let root_id = root.0 as isize;
    if root_id == host_hwnd || (overlay_hwnd != 0 && root_id == overlay_hwnd) {
        Some((cx, cy))
    } else {
        None
    }
}

/// 将 GPUI 透明 Overlay 窗口绑定为 Host 视频窗口的非置顶 Owned Popup 窗口
/// - 无标题栏/无边框 (`WS_POPUP`)
/// - 不占用独立任务栏图标 (`WS_EX_TOOLWINDOW`)
/// - 显式移除 `WS_EX_TOPMOST` 并移出全局置顶 Z-Order 队列，仅随 Host 位于其上方
pub fn attach_overlay_to_host(overlay_hwnd: isize, host_hwnd: isize) {
    let overlay = HWND(overlay_hwnd as *mut c_void);
    let rect = client_rect_in_screen(host_hwnd);
    unsafe {
        SetWindowLongPtrW(overlay, GWLP_HWNDPARENT, host_hwnd);

        let style = GetWindowLongPtrW(overlay, GWL_STYLE);
        let new_style = (style & !(WS_CAPTION.0 as isize | WS_THICKFRAME.0 as isize))
            | (WS_POPUP.0 as isize);
        SetWindowLongPtrW(overlay, GWL_STYLE, new_style);

        let ex_style = GetWindowLongPtrW(overlay, GWL_EXSTYLE);
        let new_ex_style = (ex_style
            & !(WS_EX_APPWINDOW.0 as isize | WS_EX_TOPMOST.0 as isize))
            | (WS_EX_TOOLWINDOW.0 as isize);
        SetWindowLongPtrW(overlay, GWL_EXSTYLE, new_ex_style);

        // 不传 SWP_NOZORDER，配合 HWND_NOTOPMOST 将窗口真正移出 Topmost 队列
        let (x, y, w, h, flags) = if let Some(r) = rect {
            (
                r.x,
                r.y,
                r.width,
                r.height,
                SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_ASYNCWINDOWPOS,
            )
        } else {
            (
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_ASYNCWINDOWPOS,
            )
        };
        let _ = SetWindowPos(overlay, Some(HWND_NOTOPMOST), x, y, w, h, flags);

        let final_owner = GetWindowLongPtrW(overlay, GWLP_HWNDPARENT);
        let topmost = is_window_topmost(overlay_hwnd);
        info!(
            "已绑定 Overlay HWND={overlay_hwnd:#x} -> Host HWND={host_hwnd:#x} (owner={final_owner:#x}, topmost={topmost})"
        );
    }
}

/// 判断指定窗口是否仍带有 `WS_EX_TOPMOST` 置顶标志
pub fn is_window_topmost(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let h = HWND(hwnd as *mut c_void);
    let ex_style = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) };
    (ex_style & (WS_EX_TOPMOST.0 as isize)) != 0
}

/// 在不抢夺焦点的前提下异步显示或隐藏 Overlay 窗口（避免跨线程同步 `ShowWindow` 死锁）
pub fn set_overlay_visible_no_activate(overlay_hwnd: isize, visible: bool) {
    if overlay_hwnd == 0 {
        return;
    }
    let overlay = HWND(overlay_hwnd as *mut c_void);
    unsafe {
        let _ = ShowWindowAsync(overlay, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
    }
}

/// 在 Overlay 所属主线程解除与 Host 窗口的 Owner 关系并立即异步隐藏（退出前调用防止跨线程销毁死锁）
pub fn detach_overlay_from_host(overlay_hwnd: isize) {
    if overlay_hwnd == 0 {
        return;
    }
    let overlay = HWND(overlay_hwnd as *mut c_void);
    unsafe {
        SetWindowLongPtrW(overlay, GWLP_HWNDPARENT, 0);
        let _ = ShowWindowAsync(overlay, SW_HIDE);
    }
}

/// 动态切换 Overlay 鼠标穿透状态（纯弹幕模式开启，OSD 交互模式关闭）
pub fn set_overlay_click_through(overlay_hwnd: isize, click_through: bool) {
    let overlay = HWND(overlay_hwnd as *mut c_void);
    unsafe {
        let ex_style = GetWindowLongPtrW(overlay, GWL_EXSTYLE);
        let new_ex_style = if click_through {
            ex_style | (WS_EX_TRANSPARENT.0 as isize)
        } else {
            ex_style & !(WS_EX_TRANSPARENT.0 as isize)
        };
        if new_ex_style != ex_style {
            SetWindowLongPtrW(overlay, GWL_EXSTYLE, new_ex_style);
        }
    }
}

/// 异步将 Overlay 窗口位置与尺寸同步到 Host 客户区，避免跨线程 `SetWindowPos` 死锁
pub fn sync_overlay_bounds_async(overlay_hwnd: isize, rect: RectPx) {
    if overlay_hwnd == 0 {
        return;
    }
    let overlay = HWND(overlay_hwnd as *mut c_void);
    unsafe {
        let _ = SetWindowPos(
            overlay,
            None,
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_ASYNCWINDOWPOS,
        );
    }
}
