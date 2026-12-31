use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use tracing::info;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, ShellExecuteW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GWLP_USERDATA, GetCursorPos, GetMessageW, GetWindowLongPtrW, HWND_MESSAGE,
    IsZoomed, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassExW,
    SC_MAXIMIZE, SC_MINIMIZE, SC_RESTORE, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL,
    SetForegroundWindow, SetWindowLongPtrW, ShowWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP, WM_DESTROY, WM_LBUTTONDBLCLK,
    WM_LBUTTONUP, WM_NCCREATE, WM_RBUTTONUP, WM_SYSCOMMAND, WNDCLASSEXW,
};
use windows::core::{PCWSTR, w};

const WM_BEAVER_TRAY_CALLBACK: u32 = WM_APP + 21;
const WM_BEAVER_TRAY_QUIT: u32 = WM_APP + 22;

const CMD_SHOW: usize = 1001;
const CMD_SETTINGS: usize = 1002;
const CMD_QUIT: usize = 1003;

static NEXT_TRAY_ID: AtomicU32 = AtomicU32::new(1);

/// 系统托盘交互动作
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ShowMainWindow,
    OpenSettings,
    Quit,
}

struct TrayState {
    tx: mpsc::Sender<TrayAction>,
    icon_id: u32,
}

/// Windows 原生系统托盘常驻图标（独立消息线程，Drop 时自动清理图标）
pub struct SystemTrayIcon {
    hwnd: isize,
    thread: Option<JoinHandle<()>>,
}

impl SystemTrayIcon {
    pub fn spawn(tooltip: &str) -> Result<(Self, mpsc::Receiver<TrayAction>), String> {
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<isize, String>>();
        let tip = tooltip.to_string();
        let icon_id = NEXT_TRAY_ID.fetch_add(1, Ordering::Relaxed);

        let thread = thread::Builder::new()
            .name("beaver-tray-wnd".into())
            .spawn(move || {
                let hinstance = match unsafe { GetModuleHandleW(None) } {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e.to_string()));
                        return;
                    }
                };
                let class_name = w!("BeaverSystemTrayClass");
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(tray_wnd_proc),
                    hInstance: hinstance.into(),
                    lpszClassName: class_name,
                    ..Default::default()
                };
                unsafe {
                    let atom = RegisterClassExW(&wc);
                    if atom == 0 && std::io::Error::last_os_error().raw_os_error() != Some(1410) {
                        let _ = ready_tx.send(Err("注册托盘窗口类失败".into()));
                        return;
                    }
                }

                let state = Arc::new(TrayState { tx, icon_id });
                let state_ptr = Arc::into_raw(Arc::clone(&state)) as *const c_void;

                let hwnd = match unsafe {
                    CreateWindowExW(
                        Default::default(),
                        class_name,
                        w!("BeaverTrayHost"),
                        Default::default(),
                        0,
                        0,
                        0,
                        0,
                        Some(HWND_MESSAGE),
                        None,
                        Some(hinstance.into()),
                        Some(state_ptr),
                    )
                } {
                    Ok(h) => h,
                    Err(e) => {
                        unsafe { drop(Arc::from_raw(state_ptr as *const TrayState)) };
                        let _ = ready_tx.send(Err(e.to_string()));
                        return;
                    }
                };

                let mut nid = NOTIFYICONDATAW {
                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: hwnd,
                    uID: icon_id,
                    uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                    uCallbackMessage: WM_BEAVER_TRAY_CALLBACK,
                    hIcon: crate::icon::load_app_icon_small(),
                    ..Default::default()
                };
                let wide: Vec<u16> = tip.encode_utf16().collect();
                let copy_len = wide.len().min(nid.szTip.len().saturating_sub(1));
                nid.szTip[..copy_len].copy_from_slice(&wide[..copy_len]);

                let added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() };
                if !added {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    let _ = ready_tx.send(Err("Shell_NotifyIconW(NIM_ADD) 失败".into()));
                    return;
                }

                info!("Windows 系统托盘图标已挂载 (icon_id={icon_id})");
                let _ = ready_tx.send(Ok(hwnd.0 as isize));

                let mut msg = MSG::default();
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            })
            .map_err(|e| e.to_string())?;

        let hwnd = ready_rx
            .recv()
            .map_err(|_| "托盘线程提前退出".to_string())??;

        Ok((
            Self {
                hwnd,
                thread: Some(thread),
            },
            rx,
        ))
    }
}

impl Drop for SystemTrayIcon {
    fn drop(&mut self) {
        if self.hwnd != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(self.hwnd as *mut c_void)),
                    WM_BEAVER_TRAY_QUIT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
            self.hwnd = 0;
        }
        if let Some(jh) = self.thread.take() {
            let _ = jh.join();
        }
    }
}

/// 还原并置前指定 Win32 窗口（供托盘点击与快捷键唤醒使用）
pub fn restore_and_focus_window(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let h = HWND(hwnd as *mut c_void);
    unsafe {
        let _ = ShowWindow(h, SW_RESTORE);
        let _ = SetForegroundWindow(h);
    }
}

/// 隐藏指定 Win32 窗口（用于「播放时隐藏主界面」）
pub fn hide_window_native(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let h = HWND(hwnd as *mut c_void);
    unsafe {
        let _ = ShowWindow(h, SW_HIDE);
    }
}

/// 显示并置前指定 Win32 窗口（用于播放器退出后恢复主界面）
pub fn show_window_native(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let h = HWND(hwnd as *mut c_void);
    unsafe {
        let _ = ShowWindow(h, SW_SHOW);
        let _ = SetForegroundWindow(h);
    }
}

/// 通过 DXGI 枚举本机可用的硬件 GPU 适配器名称（过滤软件 WARP 并去重）
pub fn list_d3d11_gpu_adapters() -> Vec<String> {
    let mut names = Vec::new();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return names;
    };
    let mut idx = 0u32;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(idx) } {
        idx = idx.saturating_add(1);
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
            continue;
        }
        let end = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..end])
            .trim()
            .to_string();
        if !name.is_empty() && !names.iter().any(|existing| existing == &name) {
            names.push(name);
        }
    }
    names
}

/// 调用 Windows Shell 打开指定文件或目录（支持中文路径、无黑框闪烁）
pub fn open_path_in_shell(path: &std::path::Path) -> bool {
    let mut wide: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().collect();
    wide.push(0);
    let rc = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    (rc.0 as isize) > 32
}

/// 查询指定 Win32 窗口当前是否处于最大化状态
pub fn is_window_maximized(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let h = HWND(hwnd as *mut c_void);
    unsafe { IsZoomed(h).as_bool() }
}

/// 通过标准系统命令最小化指定 Win32 窗口（支持正常态与最大化态可靠最小化）
pub fn minimize_window_native(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let h = HWND(hwnd as *mut c_void);
    unsafe {
        PostMessageW(
            Some(h),
            WM_SYSCOMMAND,
            WPARAM(SC_MINIMIZE as usize),
            LPARAM(0),
        )
        .is_ok()
    }
}

/// 在最大化与常规窗口状态之间可靠切换（规避 GPUI Windows `zoom_window()` 无法还原的缺陷）
pub fn toggle_maximize_window_native(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let h = HWND(hwnd as *mut c_void);
    let cmd = unsafe {
        if IsZoomed(h).as_bool() {
            SC_RESTORE
        } else {
            SC_MAXIMIZE
        }
    };
    unsafe { PostMessageW(Some(h), WM_SYSCOMMAND, WPARAM(cmd as usize), LPARAM(0)).is_ok() }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW;
    if msg == WM_NCCREATE {
        let cs = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrayState };
    if state_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &*state_ptr };

    match msg {
        WM_BEAVER_TRAY_CALLBACK => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            match ev {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                    let _ = state.tx.send(TrayAction::ShowMainWindow);
                }
                WM_RBUTTONUP => unsafe {
                    let Ok(menu) = CreatePopupMenu() else {
                        return LRESULT(0);
                    };
                    let _ = AppendMenuW(menu, MF_STRING, CMD_SHOW, PCWSTR(w!("显示 Beaver").as_ptr()));
                    let _ = AppendMenuW(
                        menu,
                        MF_STRING,
                        CMD_SETTINGS,
                        PCWSTR(w!("打开设置").as_ptr()),
                    );
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, PCWSTR(w!("退出 Beaver").as_ptr()));

                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    let _ = SetForegroundWindow(hwnd);
                    let _ = TrackPopupMenu(
                        menu,
                        TPM_BOTTOMALIGN | TPM_LEFTALIGN | TPM_RIGHTBUTTON,
                        pt.x,
                        pt.y,
                        Some(0),
                        hwnd,
                        None,
                    );
                    let _ = DestroyMenu(menu);
                },
                _ => {}
            }
            LRESULT(0)
        }
        windows::Win32::UI::WindowsAndMessaging::WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            match id {
                CMD_SHOW => {
                    let _ = state.tx.send(TrayAction::ShowMainWindow);
                }
                CMD_SETTINGS => {
                    let _ = state.tx.send(TrayAction::OpenSettings);
                }
                CMD_QUIT => {
                    let _ = state.tx.send(TrayAction::Quit);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_BEAVER_TRAY_QUIT => {
            let nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: state.icon_id,
                ..Default::default()
            };
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: state.icon_id,
                ..Default::default()
            };
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Arc::from_raw(state_ptr));
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
