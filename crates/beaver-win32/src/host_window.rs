use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};

use thiserror::Error;
use tracing::{error, info};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_ESCAPE, VK_F, VK_F12, VK_H, VK_I, VK_LEFT, VK_M, VK_RIGHT, VK_S, VK_SPACE, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW,
    DestroyWindow, DispatchMessageW, GWL_STYLE, GetMessageW, GetWindowLongPtrW,
    GetWindowPlacement, GetWindowRect, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCLIENT, HTLEFT,
    HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, IsIconic,
    IsZoomed, LoadCursorW, MSG, NCCALCSIZE_PARAMS, PostMessageW, PostQuitMessage, RegisterClassExW,
    SC_MINIMIZE, SW_HIDE, SW_MAXIMIZE, SW_RESTORE, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW,
    SetWindowPlacement, SetWindowPos, ShowWindow, TranslateMessage, WINDOWPLACEMENT, WM_APP,
    WM_APPCOMMAND, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_KEYDOWN, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_MOVE, WM_NCACTIVATE, WM_NCCALCSIZE,
    WM_NCHITTEST, WM_SIZE, WM_SYSCOMMAND, WM_WINDOWPOSCHANGED, WNDCLASSEXW, WS_OVERLAPPEDWINDOW,
    WS_POPUP, WS_VISIBLE,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::overlay::{
    client_rect_in_screen, set_overlay_visible_no_activate, sync_overlay_bounds_async,
};

const WM_BEAVER_TOGGLE_FULLSCREEN: u32 = WM_APP + 1;
const WM_BEAVER_SYNC_OVERLAY: u32 = WM_APP + 2;
const WM_BEAVER_CLOSE: u32 = WM_APP + 3;
const WM_BEAVER_MINIMIZE: u32 = WM_APP + 4;
const WM_BEAVER_TOGGLE_MAXIMIZE: u32 = WM_APP + 5;
const WM_BEAVER_MOVE_TO: u32 = WM_APP + 6;
const WM_BEAVER_RESIZE_TO: u32 = WM_APP + 7;
const WM_BEAVER_TOGGLE_PIP: u32 = WM_APP + 8;
const WM_BEAVER_HIDE: u32 = WM_APP + 9;

const RESIZE_BORDER_PX: i32 = 6;
const PIP_WIDTH_PX: i32 = 480;
const PIP_HEIGHT_PX: i32 = 270;
const PIP_MARGIN_PX: i32 = 24;

#[derive(Debug, Error)]
pub enum HostWindowError {
    #[error("注册 Win32 窗口类失败")]
    RegisterClass,
    #[error("创建 Win32 宿主窗口失败: {0}")]
    CreateWindow(String),
    #[error("启动 Win32 消息循环线程失败: {0}")]
    ThreadSpawn(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKey {
    Space,
    Left,
    Right,
    Up,
    Down,
    KeyF,
    KeyH,
    KeyI,
    KeyM,
    KeyS,
    F12,
    Escape,
    MediaPlayPause,
    MediaNext,
    MediaPrev,
}

#[derive(Debug, Clone)]
pub enum HostWindowEvent {
    MouseMove(i32, i32),
    MouseWheel(i16),
    LeftClick,
    DoubleClick,
    KeyDown(HostKey),
    FullscreenChanged(bool),
    MaximizedChanged(bool),
    PipChanged(bool),
    CloseRequested,
    Destroyed,
}

struct WindowSharedState {
    overlay_hwnd: AtomicIsize,
    fullscreen: AtomicBool,
    maximized: AtomicBool,
    pip: AtomicBool,
    pip_saved_rect: Mutex<Option<RECT>>,
    last_mouse_packed: AtomicU32,
    pending_move: Mutex<Option<(i32, i32)>>,
    pending_resize: Mutex<Option<(i32, i32)>>,
    event_tx: mpsc::Sender<HostWindowEvent>,
    saved_placement: Mutex<WINDOWPLACEMENT>,
    saved_style: AtomicIsize,
}

/// 线程安全的宿主窗口控制句柄
#[derive(Clone)]
pub struct HostWindowHandle {
    hwnd: isize,
    state: Arc<WindowSharedState>,
}

impl HostWindowHandle {
    pub fn hwnd(&self) -> isize {
        self.hwnd
    }

    pub fn is_fullscreen(&self) -> bool {
        self.state.fullscreen.load(Ordering::Relaxed)
    }

    pub fn is_maximized(&self) -> bool {
        self.state.maximized.load(Ordering::Relaxed)
    }

    pub fn is_pip(&self) -> bool {
        self.state.pip.load(Ordering::Relaxed)
    }

    pub fn register_overlay_hwnd(&self, overlay_hwnd: isize) {
        self.state
            .overlay_hwnd
            .store(overlay_hwnd, Ordering::SeqCst);
        let h = HWND(self.hwnd as *mut c_void);
        unsafe {
            let _ = PostMessageW(Some(h), WM_BEAVER_SYNC_OVERLAY, WPARAM(0), LPARAM(0));
        }
    }

    pub fn toggle_fullscreen(&self) {
        let h = HWND(self.hwnd as *mut c_void);
        unsafe {
            let _ = PostMessageW(Some(h), WM_BEAVER_TOGGLE_FULLSCREEN, WPARAM(0), LPARAM(0));
        }
    }

    pub fn toggle_pip(&self) {
        let h = HWND(self.hwnd as *mut c_void);
        unsafe {
            let _ = PostMessageW(Some(h), WM_BEAVER_TOGGLE_PIP, WPARAM(0), LPARAM(0));
        }
    }

    pub fn minimize(&self) {
        let h = HWND(self.hwnd as *mut c_void);
        unsafe {
            let _ = PostMessageW(Some(h), WM_BEAVER_MINIMIZE, WPARAM(0), LPARAM(0));
        }
    }

    pub fn toggle_maximize(&self) {
        let h = HWND(self.hwnd as *mut c_void);
        unsafe {
            let _ = PostMessageW(Some(h), WM_BEAVER_TOGGLE_MAXIMIZE, WPARAM(0), LPARAM(0));
        }
    }

    pub fn move_to(&self, x: i32, y: i32) {
        if let Ok(mut guard) = self.state.pending_move.lock() {
            *guard = Some((x, y));
        }
        let h = HWND(self.hwnd as *mut c_void);
        unsafe {
            let _ = PostMessageW(Some(h), WM_BEAVER_MOVE_TO, WPARAM(0), LPARAM(0));
        }
    }

    pub fn resize_to(&self, width: i32, height: i32) {
        if let Ok(mut guard) = self.state.pending_resize.lock() {
            *guard = Some((width.max(640), height.max(360)));
        }
        let h = HWND(self.hwnd as *mut c_void);
        unsafe {
            let _ = PostMessageW(Some(h), WM_BEAVER_RESIZE_TO, WPARAM(0), LPARAM(0));
        }
    }

    pub fn set_title(&self, title: &str) {
        let h = HWND(self.hwnd as *mut c_void);
        let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowTextW(
                h,
                PCWSTR(wide.as_ptr()),
            );
        }
    }

    /// 瞬间隐藏宿主窗口与 Overlay，保留 `host_hwnd` 存活直到 `mpv.shutdown()` 安全释放 D3D11 资源
    pub fn hide(&self) {
        let h = HWND(self.hwnd as *mut c_void);
        unsafe {
            let _ = PostMessageW(Some(h), WM_BEAVER_HIDE, WPARAM(0), LPARAM(0));
        }
    }

    pub fn close(&self) {
        let h = HWND(self.hwnd as *mut c_void);
        unsafe {
            let _ = PostMessageW(Some(h), WM_BEAVER_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

/// 独立线程运行的原生 Win32 视频宿主窗口（用于挂载 `libmpv --wid`）
pub struct VideoHostWindow {
    handle: HostWindowHandle,
    thread: Option<JoinHandle<()>>,
}

impl VideoHostWindow {
    pub fn spawn(
        title: String,
        width: i32,
        height: i32,
    ) -> Result<(Self, mpsc::Receiver<HostWindowEvent>), HostWindowError> {
        let (event_tx, event_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<HostWindowHandle, HostWindowError>>();

        let thread = thread::Builder::new()
            .name("beaver-host-wnd".into())
            .spawn(move || {
                // 启用 Per-Monitor DPI v2，确保跨多屏缩放清晰对齐
                unsafe {
                    let _ = SetProcessDpiAwarenessContext(
                        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                    );
                }

                let state = Arc::new(WindowSharedState {
                    overlay_hwnd: AtomicIsize::new(0),
                    fullscreen: AtomicBool::new(false),
                    maximized: AtomicBool::new(false),
                    pip: AtomicBool::new(false),
                    pip_saved_rect: Mutex::new(None),
                    last_mouse_packed: AtomicU32::new(u32::MAX),
                    pending_move: Mutex::new(None),
                    pending_resize: Mutex::new(None),
                    event_tx,
                    saved_placement: Mutex::new(WINDOWPLACEMENT::default()),
                    saved_style: AtomicIsize::new(0),
                });

                let hinstance = match unsafe { GetModuleHandleW(None) } {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = ready_tx.send(Err(HostWindowError::CreateWindow(e.to_string())));
                        return;
                    }
                };

                let class_name = w!("BeaverVideoHostClass");
                let black_brush = unsafe { CreateSolidBrush(COLORREF(0x0000_0000)) };
                let cursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };

                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
                    lpfnWndProc: Some(host_wnd_proc),
                    hInstance: hinstance.into(),
                    hIcon: crate::icon::load_app_icon_big(),
                    hIconSm: crate::icon::load_app_icon_small(),
                    hCursor: cursor,
                    hbrBackground: black_brush,
                    lpszClassName: class_name,
                    ..Default::default()
                };

                let atom = unsafe { RegisterClassExW(&wc) };
                if atom == 0 {
                    // 若同进程重复创建窗口，RegisterClassExW 会返回 0（类已存在）
                    let last = std::io::Error::last_os_error();
                    if last.raw_os_error() != Some(1410) {
                        error!("RegisterClassExW 失败: {last}");
                        let _ = ready_tx.send(Err(HostWindowError::RegisterClass));
                        return;
                    }
                }

                let title_wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
                let state_ptr = Arc::into_raw(Arc::clone(&state)) as *const c_void;

                let hwnd = match unsafe {
                    CreateWindowExW(
                        Default::default(),
                        class_name,
                        PCWSTR(title_wide.as_ptr()),
                        WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                        CW_USEDEFAULT,
                        CW_USEDEFAULT,
                        width,
                        height,
                        None,
                        None,
                        Some(hinstance.into()),
                        Some(state_ptr),
                    )
                } {
                    Ok(h) => h,
                    Err(e) => {
                        // 创建失败回收 Arc
                        unsafe { drop(Arc::from_raw(state_ptr as *const WindowSharedState)) };
                        let _ = ready_tx.send(Err(HostWindowError::CreateWindow(e.to_string())));
                        return;
                    }
                };

                // 绑定内嵌 Beaver 应用图标，启用 DWM 深色沉浸模式与圆角，并强制触发首次 WM_NCCALCSIZE，彻底消除原生白色标题栏
                crate::icon::apply_window_icon(hwnd.0 as isize);
                apply_dwm_frame_attrs(hwnd, true);
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE,
                    );
                }

                let handle = HostWindowHandle {
                    hwnd: hwnd.0 as isize,
                    state: Arc::clone(&state),
                };
                info!("Win32 视频宿主窗口已创建: HWND={:#x}", handle.hwnd());
                let _ = ready_tx.send(Ok(handle));

                let mut msg = MSG::default();
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            })
            .map_err(|e| HostWindowError::ThreadSpawn(e.to_string()))?;

        let handle = ready_rx
            .recv()
            .map_err(|_| HostWindowError::ThreadSpawn("宿主窗口线程意外提前退出".into()))??;

        Ok((
            Self {
                handle,
                thread: Some(thread),
            },
            event_rx,
        ))
    }

    pub fn handle(&self) -> HostWindowHandle {
        self.handle.clone()
    }
}

impl Drop for VideoHostWindow {
    fn drop(&mut self) {
        self.handle.close();
        if let Some(jh) = self.thread.take() {
            let _ = jh.join();
        }
    }
}

/// 应用 Windows DWM 暗色沉浸模式与窗口圆角偏好
fn apply_dwm_frame_attrs(hwnd: HWND, rounded: bool) {
    let dark = BOOL(1);
    let corner: DWM_WINDOW_CORNER_PREFERENCE = if rounded {
        DWMWCP_ROUND
    } else {
        DWMWCP_DONOTROUND
    };
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const BOOL).cast::<c_void>(),
            std::mem::size_of::<BOOL>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast::<c_void>(),
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
    }
}

fn sync_overlay_from_host(hwnd: HWND, state: &WindowSharedState) {
    let overlay_hwnd = state.overlay_hwnd.load(Ordering::Acquire);
    if overlay_hwnd == 0 {
        return;
    }
    if unsafe { IsIconic(hwnd).as_bool() } {
        set_overlay_visible_no_activate(overlay_hwnd, false);
        return;
    }
    set_overlay_visible_no_activate(overlay_hwnd, true);
    if let Some(rect) = client_rect_in_screen(hwnd.0 as isize) {
        sync_overlay_bounds_async(overlay_hwnd, rect);
    }
}

fn perform_toggle_pip(hwnd: HWND, state: &WindowSharedState) {
    let entering = !state.pip.load(Ordering::Relaxed);
    unsafe {
        if entering {
            if state.fullscreen.load(Ordering::Relaxed) {
                perform_toggle_fullscreen(hwnd, state);
            }
            if IsZoomed(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let mut saved = RECT::default();
            if GetWindowRect(hwnd, &mut saved).is_ok()
                && let Ok(mut guard) = state.pip_saved_rect.lock()
            {
                *guard = Some(saved);
            }

            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let (x, y) = if GetMonitorInfoW(monitor, &mut mi).as_bool() {
                (
                    (mi.rcWork.right - PIP_WIDTH_PX - PIP_MARGIN_PX).max(mi.rcWork.left),
                    (mi.rcWork.bottom - PIP_HEIGHT_PX - PIP_MARGIN_PX).max(mi.rcWork.top),
                )
            } else {
                (100, 100)
            };

            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                PIP_WIDTH_PX,
                PIP_HEIGHT_PX,
                SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            apply_dwm_frame_attrs(hwnd, true);
            state.pip.store(true, Ordering::Relaxed);
            let _ = state.event_tx.send(HostWindowEvent::PipChanged(true));
        } else {
            let saved = state.pip_saved_rect.lock().ok().and_then(|mut g| g.take());
            let (x, y, w, h) = if let Some(rc) = saved {
                (
                    rc.left,
                    rc.top,
                    (rc.right - rc.left).max(640),
                    (rc.bottom - rc.top).max(360),
                )
            } else {
                (80, 60, 1280, 720)
            };

            let _ = SetWindowPos(
                hwnd,
                Some(HWND_NOTOPMOST),
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            // 显式解除 Overlay 置顶，确保退出 PiP 后绝不残留 WS_EX_TOPMOST
            let overlay = state.overlay_hwnd.load(Ordering::Acquire);
            if overlay != 0 {
                let _ = SetWindowPos(
                    HWND(overlay as *mut c_void),
                    Some(HWND_NOTOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                );
            }
            apply_dwm_frame_attrs(hwnd, true);
            state.pip.store(false, Ordering::Relaxed);
            let _ = state.event_tx.send(HostWindowEvent::PipChanged(false));
        }
    }
    sync_overlay_from_host(hwnd, state);
}

fn perform_toggle_fullscreen(hwnd: HWND, state: &WindowSharedState) {
    let currently_fs = state.fullscreen.load(Ordering::Relaxed);
    if !currently_fs && state.pip.load(Ordering::Relaxed) {
        perform_toggle_pip(hwnd, state);
    }
    unsafe {
        if !currently_fs {
            let mut placement = WINDOWPLACEMENT {
                length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            let _ = GetWindowPlacement(hwnd, &mut placement);
            if let Ok(mut guard) = state.saved_placement.lock() {
                *guard = placement;
            }
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            state.saved_style.store(style, Ordering::Relaxed);

            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(monitor, &mut mi).as_bool() {
                let r = mi.rcMonitor;
                SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP.0 | WS_VISIBLE.0) as isize);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE,
                );
                state.fullscreen.store(true, Ordering::Relaxed);
                apply_dwm_frame_attrs(hwnd, false);
                let _ = state.event_tx.send(HostWindowEvent::FullscreenChanged(true));
            }
        } else {
            let saved_style = state.saved_style.load(Ordering::Relaxed);
            if saved_style != 0 {
                SetWindowLongPtrW(hwnd, GWL_STYLE, saved_style);
            }
            if let Ok(guard) = state.saved_placement.lock() {
                let _ = SetWindowPlacement(hwnd, &*guard);
            }
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOZORDER
                    | SWP_NOOWNERZORDER
                    | SWP_FRAMECHANGED
                    | SWP_NOACTIVATE
                    | SWP_NOMOVE
                    | SWP_NOSIZE,
            );
            state.fullscreen.store(false, Ordering::Relaxed);
            let zoomed = IsZoomed(hwnd).as_bool();
            state.maximized.store(zoomed, Ordering::Relaxed);
            apply_dwm_frame_attrs(hwnd, !zoomed);
            let _ = state.event_tx.send(HostWindowEvent::FullscreenChanged(false));
        }
    }
    sync_overlay_from_host(hwnd, state);
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{
        CREATESTRUCTW, GWLP_USERDATA, WM_NCCREATE,
    };

    if msg == WM_NCCREATE {
        let cs = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                cs.lpCreateParams as isize,
            );
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let state_ptr = unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA)
            as *const WindowSharedState
    };

    if state_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let state = unsafe { &*state_ptr };

    match msg {
        WM_NCCALCSIZE => {
            // 去除原生非客户区白色标题栏；最大化时将客户区夹紧到当前显示器工作区，防止遮挡任务栏
            if wparam.0 != 0
                && !state.fullscreen.load(Ordering::Relaxed)
                && unsafe { IsZoomed(hwnd).as_bool() }
            {
                let params = unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) };
                let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if unsafe { GetMonitorInfoW(monitor, &mut mi).as_bool() } {
                    params.rgrc[0] = mi.rcWork;
                }
            }
            LRESULT(0)
        }
        WM_NCACTIVATE => {
            // 阻止非客户区在激活/失焦时绘制浅色默认细边框
            if unsafe { IsIconic(hwnd).as_bool() } {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            } else {
                LRESULT(1)
            }
        }
        WM_NCHITTEST => {
            if state.fullscreen.load(Ordering::Relaxed)
                || unsafe { IsZoomed(hwnd).as_bool() }
            {
                return LRESULT(HTCLIENT as isize);
            }
            let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
            let mut rc = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut rc).is_ok() } {
                let on_left = x < rc.left + RESIZE_BORDER_PX;
                let on_right = x >= rc.right - RESIZE_BORDER_PX;
                let on_top = y < rc.top + RESIZE_BORDER_PX;
                let on_bottom = y >= rc.bottom - RESIZE_BORDER_PX;
                let hit = match (on_left, on_right, on_top, on_bottom) {
                    (true, _, true, _) => HTTOPLEFT,
                    (_, true, true, _) => HTTOPRIGHT,
                    (true, _, _, true) => HTBOTTOMLEFT,
                    (_, true, _, true) => HTBOTTOMRIGHT,
                    (true, _, _, _) => HTLEFT,
                    (_, true, _, _) => HTRIGHT,
                    (_, _, true, _) => HTTOP,
                    (_, _, _, true) => HTBOTTOM,
                    _ => HTCLIENT,
                };
                LRESULT(hit as isize)
            } else {
                LRESULT(HTCLIENT as isize)
            }
        }
        WM_SIZE => {
            if !state.fullscreen.load(Ordering::Relaxed) {
                let zoomed = unsafe { IsZoomed(hwnd).as_bool() };
                let prev = state.maximized.swap(zoomed, Ordering::Relaxed);
                if prev != zoomed {
                    apply_dwm_frame_attrs(hwnd, !zoomed);
                    let _ = state.event_tx.send(HostWindowEvent::MaximizedChanged(zoomed));
                }
            }
            sync_overlay_from_host(hwnd, state);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_WINDOWPOSCHANGED | WM_MOVE => {
            sync_overlay_from_host(hwnd, state);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_DPICHANGED => {
            let suggested = unsafe { &*(lparam.0 as *const RECT) };
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            sync_overlay_from_host(hwnd, state);
            LRESULT(0)
        }
        WM_BEAVER_SYNC_OVERLAY => {
            sync_overlay_from_host(hwnd, state);
            LRESULT(0)
        }
        WM_BEAVER_TOGGLE_FULLSCREEN => {
            perform_toggle_fullscreen(hwnd, state);
            LRESULT(0)
        }
        WM_BEAVER_TOGGLE_PIP => {
            perform_toggle_pip(hwnd, state);
            LRESULT(0)
        }
        WM_BEAVER_MINIMIZE => {
            if state.fullscreen.load(Ordering::Relaxed) {
                perform_toggle_fullscreen(hwnd, state);
            }
            let overlay = state.overlay_hwnd.load(Ordering::Acquire);
            if overlay != 0 {
                set_overlay_visible_no_activate(overlay, false);
            }
            unsafe {
                let _ = DefWindowProcW(hwnd, WM_SYSCOMMAND, WPARAM(SC_MINIMIZE as usize), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_BEAVER_TOGGLE_MAXIMIZE => {
            if state.pip.load(Ordering::Relaxed) {
                perform_toggle_pip(hwnd, state);
            } else if state.fullscreen.load(Ordering::Relaxed) {
                perform_toggle_fullscreen(hwnd, state);
            } else {
                unsafe {
                    if IsZoomed(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                    } else {
                        let _ = ShowWindow(hwnd, SW_MAXIMIZE);
                    }
                }
            }
            LRESULT(0)
        }
        WM_BEAVER_MOVE_TO => {
            let next_pos = state.pending_move.lock().ok().and_then(|mut g| g.take());
            if let Some((x, y)) = next_pos {
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        x,
                        y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                sync_overlay_from_host(hwnd, state);
            }
            LRESULT(0)
        }
        WM_BEAVER_RESIZE_TO => {
            let next_size = state.pending_resize.lock().ok().and_then(|mut g| g.take());
            if let Some((w, h)) = next_size {
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        0,
                        0,
                        w,
                        h,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                sync_overlay_from_host(hwnd, state);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
            let packed = ((x as u16 as u32) << 16) | (y as u16 as u32);
            let prev = state.last_mouse_packed.load(Ordering::Relaxed);
            let should_send = if prev == u32::MAX {
                true
            } else {
                let px = (prev >> 16) as u16 as i16 as i32;
                let py = (prev & 0xFFFF) as u16 as i16 as i32;
                (x - px).abs() + (y - py).abs() >= 2
            };
            if should_send {
                state.last_mouse_packed.store(packed, Ordering::Relaxed);
                let _ = state.event_tx.send(HostWindowEvent::MouseMove(x, y));
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
            if delta != 0 {
                let _ = state.event_tx.send(HostWindowEvent::MouseWheel(delta));
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let _ = state.event_tx.send(HostWindowEvent::LeftClick);
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let _ = state.event_tx.send(HostWindowEvent::DoubleClick);
            perform_toggle_fullscreen(hwnd, state);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let mapped = if vk == VK_SPACE.0 {
                Some(HostKey::Space)
            } else if vk == VK_LEFT.0 {
                Some(HostKey::Left)
            } else if vk == VK_RIGHT.0 {
                Some(HostKey::Right)
            } else if vk == VK_UP.0 {
                Some(HostKey::Up)
            } else if vk == VK_DOWN.0 {
                Some(HostKey::Down)
            } else if vk == VK_F.0 {
                Some(HostKey::KeyF)
            } else if vk == VK_H.0 {
                Some(HostKey::KeyH)
            } else if vk == VK_I.0 {
                Some(HostKey::KeyI)
            } else if vk == VK_M.0 {
                Some(HostKey::KeyM)
            } else if vk == VK_S.0 {
                Some(HostKey::KeyS)
            } else if vk == VK_F12.0 {
                Some(HostKey::F12)
            } else if vk == VK_ESCAPE.0 {
                Some(HostKey::Escape)
            } else {
                None
            };
            if let Some(k) = mapped {
                let _ = state.event_tx.send(HostWindowEvent::KeyDown(k));
            }
            LRESULT(0)
        }
        WM_APPCOMMAND => {
            // GET_APPCOMMAND_LPARAM: HIWORD(lParam) & !FAPPCOMMAND_MASK
            let cmd = ((lparam.0 as u32) >> 16) & 0x0FFF;
            let mapped = match cmd {
                14 => Some(HostKey::MediaPlayPause), // APPCOMMAND_MEDIA_PLAY_PAUSE
                11 => Some(HostKey::MediaNext),      // APPCOMMAND_MEDIA_NEXTTRACK
                12 => Some(HostKey::MediaPrev),      // APPCOMMAND_MEDIA_PREVIOUSTRACK
                _ => None,
            };
            if let Some(k) = mapped {
                let _ = state.event_tx.send(HostWindowEvent::KeyDown(k));
                LRESULT(1)
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        WM_BEAVER_HIDE => {
            let overlay = state.overlay_hwnd.load(Ordering::Acquire);
            if overlay != 0 {
                set_overlay_visible_no_activate(overlay, false);
            }
            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
            LRESULT(0)
        }
        WM_BEAVER_CLOSE => {
            let overlay = state.overlay_hwnd.load(Ordering::Acquire);
            if overlay != 0 {
                set_overlay_visible_no_activate(overlay, false);
            }
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_CLOSE => {
            // 不在此处提前 DestroyWindow：先隐藏窗口并通知主线程优雅退出，
            // 待 mpv.shutdown() 完成 D3D11/DXGI 销毁后由 drop(host_win) 投递 WM_BEAVER_CLOSE。
            let overlay = state.overlay_hwnd.load(Ordering::Acquire);
            if overlay != 0 {
                set_overlay_visible_no_activate(overlay, false);
            }
            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
            let _ = state.event_tx.send(HostWindowEvent::CloseRequested);
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = state.event_tx.send(HostWindowEvent::Destroyed);
            // 释放创建时 Arc::into_raw 持有的引用
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(
                    hwnd,
                    GWLP_USERDATA,
                    0,
                );
                drop(Arc::from_raw(state_ptr));
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
