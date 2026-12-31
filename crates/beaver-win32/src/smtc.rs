use std::ffi::c_void;
use std::sync::mpsc;

use tracing::{info, warn};
use windows::Foundation::TypedEventHandler;
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, SystemMediaTransportControls,
    SystemMediaTransportControlsButton, SystemMediaTransportControlsButtonPressedEventArgs,
};
use windows::Win32::Foundation::{HWND, RPC_E_CHANGED_MODE, S_FALSE, S_OK};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::core::HSTRING;

/// Windows 系统媒体传输控制（SMTC）动作事件
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtcCommand {
    Play,
    Pause,
    Next,
    Previous,
    Stop,
}

/// 绑定到 Win32 视频宿主窗口的原生 SMTC 控制器
pub struct SmtcController {
    controls: SystemMediaTransportControls,
    button_token: i64,
}

// WinRT Agile 对象支持跨线程访问
unsafe impl Send for SmtcController {}
unsafe impl Sync for SmtcController {}

impl SmtcController {
    /// 附着到指定 Win32 宿主窗口；任意环境不兼容时优雅降级返回 `None`
    pub fn attach(host_hwnd: isize) -> Option<(Self, mpsc::Receiver<SmtcCommand>)> {
        if host_hwnd == 0 {
            return None;
        }
        unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            if hr != S_OK && hr != S_FALSE && hr != RPC_E_CHANGED_MODE {
                warn!("SMTC CoInitializeEx 失败: {hr:?}");
                return None;
            }
        }

        let interop =
            match windows::core::factory::<
                SystemMediaTransportControls,
                ISystemMediaTransportControlsInterop,
            >() {
                Ok(f) => f,
                Err(e) => {
                    warn!("获取 ISystemMediaTransportControlsInterop 失败: {e}");
                    return None;
                }
            };

        let controls: SystemMediaTransportControls = match unsafe {
            interop.GetForWindow(HWND(host_hwnd as *mut c_void))
        } {
            Ok(c) => c,
            Err(e) => {
                warn!("SMTC GetForWindow 失败: {e}");
                return None;
            }
        };

        let _ = controls.SetIsEnabled(true);
        let _ = controls.SetIsPlayEnabled(true);
        let _ = controls.SetIsPauseEnabled(true);
        let _ = controls.SetIsStopEnabled(true);
        let _ = controls.SetIsNextEnabled(false);
        let _ = controls.SetIsPreviousEnabled(false);
        let _ = controls.SetPlaybackStatus(MediaPlaybackStatus::Closed);

        let (tx, rx) = mpsc::channel();
        let handler = TypedEventHandler::<
            SystemMediaTransportControls,
            SystemMediaTransportControlsButtonPressedEventArgs,
        >::new(move |_sender, args| {
            if let Some(ev) = args.as_ref()
                && let Ok(btn) = ev.Button()
            {
                let mapped = match btn {
                    SystemMediaTransportControlsButton::Play => Some(SmtcCommand::Play),
                    SystemMediaTransportControlsButton::Pause => Some(SmtcCommand::Pause),
                    SystemMediaTransportControlsButton::Next => Some(SmtcCommand::Next),
                    SystemMediaTransportControlsButton::Previous => Some(SmtcCommand::Previous),
                    SystemMediaTransportControlsButton::Stop => Some(SmtcCommand::Stop),
                    _ => None,
                };
                if let Some(cmd) = mapped {
                    let _ = tx.send(cmd);
                }
            }
            Ok(())
        });

        let button_token = match controls.ButtonPressed(&handler) {
            Ok(tok) => tok,
            Err(e) => {
                warn!("SMTC 注册 ButtonPressed 失败: {e}");
                return None;
            }
        };

        info!("Windows SMTC 系统媒体控制已绑定到宿主窗口 {host_hwnd:#x}");
        Some((
            Self {
                controls,
                button_token,
            },
            rx,
        ))
    }

    /// 同步媒体标题与副标题至系统媒体浮层
    pub fn update_metadata(&self, title: &str, subtitle: &str) {
        if let Ok(updater) = self.controls.DisplayUpdater() {
            let _ = updater.SetType(MediaPlaybackType::Video);
            if let Ok(video) = updater.VideoProperties() {
                let _ = video.SetTitle(&HSTRING::from(title));
                let _ = video.SetSubtitle(&HSTRING::from(subtitle));
            }
            let _ = updater.Update();
        }
    }

    /// 同步播放/暂停状态与上下集按钮可用性
    pub fn update_playback_state(&self, paused: bool, has_prev: bool, has_next: bool) {
        let status = if paused {
            MediaPlaybackStatus::Paused
        } else {
            MediaPlaybackStatus::Playing
        };
        let _ = self.controls.SetPlaybackStatus(status);
        let _ = self.controls.SetIsPreviousEnabled(has_prev);
        let _ = self.controls.SetIsNextEnabled(has_next);
    }
}

impl Drop for SmtcController {
    fn drop(&mut self) {
        let _ = self.controls.RemoveButtonPressed(self.button_token);
        let _ = self.controls.SetPlaybackStatus(MediaPlaybackStatus::Closed);
        let _ = self.controls.SetIsEnabled(false);
    }
}
