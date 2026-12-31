//! Beaver Windows 原生窗口宿主、Owned Overlay 透明层随动绑定、DPAPI 加密与系统代理工具。

pub mod dpapi;
pub mod host_window;
pub mod icon;
pub mod overlay;
pub mod power;
pub mod proxy;
pub mod smtc;
pub mod tray;
pub mod url_scheme;

pub use dpapi::{DpapiError, dpapi_protect, dpapi_unprotect};
pub use host_window::{HostKey, HostWindowEvent, HostWindowHandle, VideoHostWindow};
pub use icon::{
    APP_ICON_RESOURCE_ID, apply_window_icon, load_app_icon_big, load_app_icon_small,
};
pub use overlay::{
    RectPx, attach_overlay_to_host, client_rect_in_screen, cursor_pos_screen,
    detach_overlay_from_host, extract_hwnd_from_raw, is_cursor_over_window_tree,
    is_left_mouse_down, is_window_topmost, set_overlay_click_through,
    set_overlay_visible_no_activate, sync_overlay_bounds_async, window_rect_screen,
};
pub use power::WakeLock;
pub use proxy::{detect_windows_system_proxy, normalize_winhttp_proxy};
pub use smtc::{SmtcCommand, SmtcController};
pub use tray::{
    SystemTrayIcon, TrayAction, hide_window_native, is_window_maximized, list_d3d11_gpu_adapters,
    minimize_window_native, open_path_in_shell, restore_and_focus_window, show_window_native,
    toggle_maximize_window_native,
};
pub use url_scheme::{
    BeaverDeepLink, is_beaver_url_scheme_registered, parse_beaver_url, register_beaver_url_scheme,
    unregister_beaver_url_scheme,
};
