#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

extern crate gpui_kit as gpui;

mod danmaku;
mod overlay_ui;

use std::sync::{Arc, Mutex};
use std::thread;

use beaver_core::{
    ChapterInfo, HdrMode, SkipMarkerMode, SkipSegmentKind, VideoBackend, VideoOutputDriver,
    match_language_code,
};
use beaver_ipc::{PlayerControlCommand, PlayerToApp};
use beaver_mpv::{MpvConfig, MpvEventNotification, MpvPlayer, MpvTrackKind, find_shader_dir};
use beaver_win32::{
    HostKey, HostWindowEvent, SmtcCommand, SmtcController, VideoHostWindow, attach_overlay_to_host,
    extract_hwnd_from_raw,
};
use clap::Parser;
use gpui_kit::*;
use overlay_ui::{
    OverlayView, PlayerSharedState, adjust_volume_shared, apply_control_command, run_ipc_loop,
    skip_active_segment, take_screenshot_now, toggle_mute_shared,
};
use raw_window_handle::HasWindowHandle;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(name = "beaver-player", about = "Beaver 独立 libmpv + GPUI 透明弹幕播放器")]
struct CliArgs {
    /// 主程序创建的 Named Pipe 路径
    #[arg(long)]
    pipe: Option<String>,
    /// 主程序分配的一次性认证令牌
    #[arg(long)]
    token: Option<String>,
    /// 直接播放指定本地文件或 URL
    #[arg(long)]
    standalone: Option<String>,
    /// 视频输出驱动（`gpu-next` / `gpu`）
    #[arg(long)]
    vo: Option<String>,
    /// 视频渲染后端（`d3d11` / `vulkan`）
    #[arg(long)]
    gpu_api: Option<String>,
    /// 指定 D3D11 渲染 GPU 适配器名称
    #[arg(long)]
    d3d11_adapter: Option<String>,
    /// 自定义 `mpv.conf` 路径
    #[arg(long)]
    mpv_conf: Option<String>,
    /// 自定义 `input.conf` 路径
    #[arg(long)]
    input_conf: Option<String>,
    /// `libmpv` 日志文件路径
    #[arg(long)]
    mpv_log_file: Option<String>,
    /// 启动时默认进入全屏
    #[arg(long, default_value_t = false)]
    start_fullscreen: bool,
}

fn main() -> anyhow::Result<()> {
    beaver_core::install_panic_hook("beaver-player");
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let args = CliArgs::parse();
    info!("Beaver Player 启动: {:?}", args);

    // 1. 在独立线程启动原生 Win32 宿主窗口
    let (host_win, host_rx) = VideoHostWindow::spawn("Beaver Player".to_string(), 1280, 720)?;
    let host_handle = host_win.handle();
    let host_hwnd = host_handle.hwnd();

    let vo_driver = match args.vo.as_deref() {
        Some("gpu") => VideoOutputDriver::Gpu,
        _ => VideoOutputDriver::GpuNext,
    };
    let video_backend = match args.gpu_api.as_deref() {
        Some("vulkan") => VideoBackend::Vulkan,
        _ => VideoBackend::D3d11,
    };
    // 2. 用宿主 HWND 初始化 libmpv (vo=gpu-next/gpu + HDR 直通 + 可选 GPU/配置/日志)
    let mpv_config = MpvConfig {
        wid: Some(host_hwnd as i64),
        vo_driver,
        video_backend,
        d3d11_adapter: args.d3d11_adapter.clone(),
        hdr_mode: HdrMode::AutoPassthrough,
        // IPC 模式下等待主程序下发 PlayLoad 后再按用户设置决定是否启用磁盘缓存
        disk_cache_dir: args
            .standalone
            .as_ref()
            .map(|_| beaver_core::player_cache_dir()),
        shader_paths: Vec::new(),
        explicit_dll_path: None,
        mpv_conf_path: args.mpv_conf.as_ref().map(std::path::PathBuf::from),
        input_conf_path: args.input_conf.as_ref().map(std::path::PathBuf::from),
        log_file_path: args.mpv_log_file.as_ref().map(std::path::PathBuf::from),
    };

    let (mpv_raw, mpv_rx) = match MpvPlayer::new(mpv_config) {
        Ok(res) => res,
        Err(e) => {
            error!("初始化 libmpv 失败: {e}");
            return Err(e.into());
        }
    };
    let mpv = Arc::new(mpv_raw);
    let shared = Arc::new(Mutex::new(PlayerSharedState::new()));
    {
        let mut st = shared.lock().unwrap();
        st.mpv_version = mpv.api_version();
        st.input_conf_path = args.input_conf.as_ref().map(std::path::PathBuf::from);
    }
    if args.start_fullscreen {
        host_handle.toggle_fullscreen();
    }

    // 2.5 在独立后台线程初始化并监听 Windows 原生 SMTC（避免在主线程调用 MTA 冲突 GPUI 所需的 STA/OLE）
    {
        let shared_smtc = Arc::clone(&shared);
        let mpv_smtc = Arc::clone(&mpv);
        let host_smtc = host_handle.clone();
        let shader_dir_smtc = find_shader_dir();
        thread::Builder::new()
            .name("beaver-smtc-events".into())
            .spawn(move || {
                let Some((ctrl, smtc_rx)) = SmtcController::attach(host_hwnd) else {
                    return;
                };
                let ctrl = Arc::new(ctrl);
                if let Ok(mut st) = shared_smtc.lock() {
                    ctrl.update_metadata(&st.title, "准备就绪");
                    ctrl.update_playback_state(
                        st.paused,
                        st.has_prev_episode,
                        st.has_next_episode,
                    );
                    st.smtc = Some(Arc::clone(&ctrl));
                }
                while let Ok(cmd) = smtc_rx.recv() {
                    match cmd {
                        SmtcCommand::Play => {
                            apply_control_command(
                                PlayerControlCommand::SetPaused(false),
                                &shared_smtc,
                                &mpv_smtc,
                                &host_smtc,
                                shader_dir_smtc.as_ref(),
                            );
                        }
                        SmtcCommand::Pause | SmtcCommand::Stop => {
                            apply_control_command(
                                PlayerControlCommand::SetPaused(true),
                                &shared_smtc,
                                &mpv_smtc,
                                &host_smtc,
                                shader_dir_smtc.as_ref(),
                            );
                        }
                        SmtcCommand::Previous => {
                            if let Ok(mut st) = shared_smtc.lock() {
                                st.request_episode_delta(-1);
                            }
                        }
                        SmtcCommand::Next => {
                            if let Ok(mut st) = shared_smtc.lock() {
                                st.request_episode_delta(1);
                            }
                        }
                    }
                }
            })?;
    }

    // 3. 转发 libmpv 属性/事件到共享状态
    let shared_mpv = Arc::clone(&shared);
    let mpv_bridge = Arc::clone(&mpv);
    thread::Builder::new()
        .name("beaver-mpv-bridge".into())
        .spawn(move || {
            while let Ok(ev) = mpv_rx.recv() {
                if matches!(
                    ev,
                    MpvEventNotification::TracksChanged | MpvEventNotification::FileLoaded
                ) {
                    let mut tracks = mpv_bridge.get_tracks().unwrap_or_default();
                    let mut applied_any = false;
                    let (apply_aid, apply_sid, apply_ssid) = {
                        let mut st = shared_mpv.lock().unwrap();
                        let audio_tracks: Vec<_> = tracks
                            .iter()
                            .filter(|t| t.kind == MpvTrackKind::Audio)
                            .collect();
                        let sub_tracks: Vec<_> = tracks
                            .iter()
                            .filter(|t| t.kind == MpvTrackKind::Sub)
                            .collect();

                        let mut next_aid: Option<i64> = None;
                        if let Some(pos) = st.pending_audio_track {
                            if !audio_tracks.is_empty() {
                                st.pending_audio_track.take();
                                st.pending_audio_lang.take();
                                next_aid = audio_tracks
                                    .iter()
                                    .find(|t| t.id == pos)
                                    .or_else(|| audio_tracks.get((pos - 1).max(0) as usize))
                                    .map(|t| t.id);
                            }
                        } else if let Some(pref_lang) = st.pending_audio_lang.clone()
                            && !audio_tracks.is_empty()
                        {
                            st.pending_audio_lang.take();
                            next_aid = audio_tracks
                                .iter()
                                .find(|t| {
                                    match_language_code(
                                        t.lang.as_deref(),
                                        t.title.as_deref(),
                                        &pref_lang,
                                    )
                                })
                                .map(|t| t.id);
                        }

                        let mut next_sid: Option<Option<i64>> = None;
                        if st.pending_subtitle_track == Some(0) {
                            st.pending_subtitle_track.take();
                            st.pending_subtitle_title.take();
                            st.pending_subtitle_lang.take();
                            next_sid = Some(None);
                        } else if let Some(target_title) = st.pending_subtitle_title.clone() {
                            let target_lower = target_title.to_lowercase();
                            let matched = tracks.iter().find(|t| {
                                t.kind == MpvTrackKind::Sub
                                    && t.title.as_deref().is_some_and(|name| {
                                        let name_lower = name.to_lowercase();
                                        name == target_title
                                            || name_lower.contains(&target_lower)
                                            || target_lower.contains(&name_lower)
                                    })
                            });
                            if let Some(t) = matched {
                                st.pending_subtitle_title.take();
                                st.pending_subtitle_track.take();
                                st.pending_subtitle_lang.take();
                                next_sid = Some(Some(t.id));
                            }
                        } else if let Some(pos) = st.pending_subtitle_track
                            && pos > 0
                        {
                            if !sub_tracks.is_empty() {
                                st.pending_subtitle_track.take();
                                st.pending_subtitle_lang.take();
                                if let Some(t) = sub_tracks
                                    .iter()
                                    .find(|t| t.id == pos)
                                    .or_else(|| sub_tracks.get((pos - 1).max(0) as usize))
                                {
                                    next_sid = Some(Some(t.id));
                                }
                            }
                        } else if let Some(pref_lang) = st.pending_subtitle_lang.clone()
                            && !sub_tracks.is_empty()
                        {
                            st.pending_subtitle_lang.take();
                            if pref_lang == "off" {
                                next_sid = Some(None);
                            } else if let Some(t) = sub_tracks.iter().find(|t| {
                                match_language_code(
                                    t.lang.as_deref(),
                                    t.title.as_deref(),
                                    &pref_lang,
                                )
                            }) {
                                next_sid = Some(Some(t.id));
                            }
                        }

                        // 次字幕（双字幕）预选或按首选次字幕语言自动匹配（避开与主字幕相同轨）
                        let primary_chosen_id = next_sid
                            .flatten()
                            .or_else(|| {
                                sub_tracks
                                    .iter()
                                    .find(|t| t.selected && t.main_selection != Some(2))
                                    .map(|t| t.id)
                            });
                        let mut next_ssid: Option<Option<i64>> = None;
                        if st.pending_secondary_subtitle_track == Some(0) {
                            st.pending_secondary_subtitle_track.take();
                            st.pending_secondary_subtitle_title.take();
                            st.pending_secondary_subtitle_lang.take();
                            next_ssid = Some(None);
                        } else if let Some(target_title) =
                            st.pending_secondary_subtitle_title.clone()
                        {
                            let target_lower = target_title.to_lowercase();
                            let matched = tracks.iter().find(|t| {
                                t.kind == MpvTrackKind::Sub
                                    && t.title.as_deref().is_some_and(|name| {
                                        let name_lower = name.to_lowercase();
                                        name == target_title
                                            || name_lower.contains(&target_lower)
                                            || target_lower.contains(&name_lower)
                                    })
                            });
                            if let Some(t) = matched {
                                st.pending_secondary_subtitle_title.take();
                                st.pending_secondary_subtitle_track.take();
                                st.pending_secondary_subtitle_lang.take();
                                next_ssid = Some(Some(t.id));
                            }
                        } else if let Some(pos) = st.pending_secondary_subtitle_track
                            && pos > 0
                        {
                            if !sub_tracks.is_empty() {
                                st.pending_secondary_subtitle_track.take();
                                st.pending_secondary_subtitle_lang.take();
                                if let Some(t) = sub_tracks
                                    .iter()
                                    .find(|t| t.id == pos)
                                    .or_else(|| sub_tracks.get((pos - 1).max(0) as usize))
                                {
                                    next_ssid = Some(Some(t.id));
                                }
                            }
                        } else if let Some(pref_lang) = st.pending_secondary_subtitle_lang.clone()
                            && !sub_tracks.is_empty()
                        {
                            st.pending_secondary_subtitle_lang.take();
                            if pref_lang != "off"
                                && let Some(t) = sub_tracks.iter().find(|t| {
                                    Some(t.id) != primary_chosen_id
                                        && match_language_code(
                                            t.lang.as_deref(),
                                            t.title.as_deref(),
                                            &pref_lang,
                                        )
                                })
                            {
                                next_ssid = Some(Some(t.id));
                            }
                        }

                        (next_aid, next_sid, next_ssid)
                    };

                    if let Some(tid) = apply_aid
                        && mpv_bridge.set_audio_track(Some(tid)).is_ok()
                    {
                        applied_any = true;
                    }
                    if let Some(sid_opt) = apply_sid
                        && mpv_bridge.set_primary_subtitle(sid_opt).is_ok()
                    {
                        applied_any = true;
                    }
                    if let Some(ssid_opt) = apply_ssid
                        && mpv_bridge.set_secondary_subtitle(ssid_opt).is_ok()
                    {
                        applied_any = true;
                    }
                    if applied_any {
                        tracks = mpv_bridge.get_tracks().unwrap_or(tracks);
                    }
                    if let Ok(mut st) = shared_mpv.lock() {
                        if matches!(ev, MpvEventNotification::FileLoaded) {
                            st.loading_media = false;
                        }
                        st.tracks = tracks;
                        st.bump_rev();
                    }
                    continue;
                }
                if matches!(ev, MpvEventNotification::ChaptersChanged) {
                    if let Ok(ch_list) = mpv_bridge.get_chapters()
                        && !ch_list.is_empty()
                    {
                        let mapped: Vec<ChapterInfo> = ch_list
                            .into_iter()
                            .map(|c| ChapterInfo {
                                name: c.title,
                                start_sec: c.time_sec,
                                image_url: None,
                            })
                            .collect();
                        if let Ok(mut st) = shared_mpv.lock() {
                            st.chapters = mapped;
                            st.bump_rev();
                        }
                    }
                    continue;
                }
                let auto_skip_target = if let Ok(mut st) = shared_mpv.lock() {
                    let mut target = None;
                    match ev {
                        MpvEventNotification::TimePos(v) => {
                            st.position_sec = v;
                            if v > 0.01 {
                                st.loading_media = false;
                            }
                            if st.skip_mode == SkipMarkerMode::Auto
                                && let Some(seg) = st.active_skip_segment(v)
                                && !st
                                    .auto_skipped_starts
                                    .iter()
                                    .any(|&s| (s - seg.start_sec).abs() < 1.0)
                            {
                                st.auto_skipped_starts.push(seg.start_sec);
                                let msg = match seg.kind {
                                    SkipSegmentKind::Intro => "已自动跳过片头",
                                    SkipSegmentKind::Outro => "已自动跳过片尾",
                                };
                                st.set_toast(msg);
                                target = Some(seg.end_sec);
                            }
                        }
                        MpvEventNotification::Duration(v) => {
                            st.duration_sec = v;
                            st.danmaku.update_duration(v);
                        }
                        MpvEventNotification::CacheTime(v) => {
                            st.cache_time_sec = v.max(0.0);
                        }
                        MpvEventNotification::CacheSpeed(bps) => {
                            st.cache_speed_bps = bps;
                        }
                        MpvEventNotification::StartFile => {
                            st.cache_speed_bps = 0;
                        }
                        MpvEventNotification::Pause(v) => {
                            st.paused = v;
                            if let Some(smtc) = &st.smtc {
                                smtc.update_playback_state(
                                    v,
                                    st.has_prev_episode,
                                    st.has_next_episode,
                                );
                            }
                        }
                        MpvEventNotification::Speed(v) => st.speed = v,
                        MpvEventNotification::PausedForCache(v) => st.buffering = v,
                        MpvEventNotification::Volume(v) => st.volume = v,
                        MpvEventNotification::Mute(m) => st.muted = m,
                        MpvEventNotification::EndFile { error, .. } => {
                            st.cache_speed_bps = 0;
                            if error != 0 {
                                st.loading_media = false;
                            }
                        }
                        MpvEventNotification::Shutdown => {
                            st.should_quit = true;
                            st.bump_rev();
                            break;
                        }
                        _ => {}
                    }
                    st.bump_rev();
                    target
                } else {
                    None
                };
                if let Some(target_end) = auto_skip_target {
                    let _ = mpv_bridge.seek_absolute(target_end);
                }
            }
        })?;

    // 4. 转发 Win32 Host 窗口事件（全屏/鼠标/按键/关闭）
    let shared_host = Arc::clone(&shared);
    let mpv_host = Arc::clone(&mpv);
    let handle_host = host_handle.clone();
    let shader_dir = find_shader_dir();
    thread::Builder::new()
        .name("beaver-host-events".into())
        .spawn(move || {
            while let Ok(ev) = host_rx.recv() {
                match ev {
                    HostWindowEvent::FullscreenChanged(fs) => {
                        if let Ok(mut st) = shared_host.lock() {
                            st.fullscreen = fs;
                            st.bump_rev();
                        }
                    }
                    HostWindowEvent::MaximizedChanged(m) => {
                        if let Ok(mut st) = shared_host.lock() {
                            st.maximized = m;
                            st.bump_rev();
                        }
                    }
                    HostWindowEvent::PipChanged(p) => {
                        if let Ok(mut st) = shared_host.lock() {
                            st.pip = p;
                            st.touch_activity();
                            st.bump_rev();
                        }
                    }
                    HostWindowEvent::KeyDown(key) => {
                        match key {
                            HostKey::Up => {
                                adjust_volume_shared(&shared_host, &mpv_host, 10.0);
                            }
                            HostKey::Down => {
                                adjust_volume_shared(&shared_host, &mpv_host, -10.0);
                            }
                            HostKey::KeyM => {
                                toggle_mute_shared(&shared_host, &mpv_host);
                            }
                            HostKey::KeyI => {
                                handle_host.toggle_pip();
                            }
                            HostKey::KeyS => {
                                skip_active_segment(&shared_host, &mpv_host, &handle_host, shader_dir.as_ref());
                            }
                            HostKey::F12 => {
                                take_screenshot_now(&shared_host, &mpv_host);
                            }
                            HostKey::MediaPrev => {
                                if let Ok(mut st) = shared_host.lock() {
                                    st.request_episode_delta(-1);
                                }
                            }
                            HostKey::MediaNext => {
                                if let Ok(mut st) = shared_host.lock() {
                                    st.request_episode_delta(1);
                                }
                            }
                            other => {
                                let cmd = match other {
                                    HostKey::Space | HostKey::MediaPlayPause => {
                                        Some(PlayerControlCommand::TogglePause)
                                    }
                                    HostKey::Left => Some(PlayerControlCommand::SeekRelative(-10.0)),
                                    HostKey::Right => Some(PlayerControlCommand::SeekRelative(10.0)),
                                    HostKey::KeyF => Some(PlayerControlCommand::ToggleFullscreen),
                                    HostKey::KeyH => Some(PlayerControlCommand::ToggleOsd),
                                    HostKey::Escape => {
                                        if handle_host.is_fullscreen() {
                                            Some(PlayerControlCommand::ToggleFullscreen)
                                        } else {
                                            None
                                        }
                                    }
                                    HostKey::Up
                                    | HostKey::Down
                                    | HostKey::KeyM
                                    | HostKey::KeyI
                                    | HostKey::KeyS
                                    | HostKey::F12
                                    | HostKey::MediaNext
                                    | HostKey::MediaPrev => None,
                                };
                                if let Some(c) = cmd {
                                    apply_control_command(
                                        c,
                                        &shared_host,
                                        &mpv_host,
                                        &handle_host,
                                        shader_dir.as_ref(),
                                    );
                                }
                            }
                        }
                        if let Ok(mut st) = shared_host.lock() {
                            st.touch_activity();
                        }
                    }
                    HostWindowEvent::CloseRequested | HostWindowEvent::Destroyed => {
                        if let Ok(mut st) = shared_host.lock() {
                            st.should_quit = true;
                            let pos = st.position_sec;
                            if let Some(tx) = &st.ipc_event_tx {
                                let _ = tx.send(PlayerToApp::PlaybackStopped {
                                    final_position_sec: pos,
                                    reason: "window_close".to_string(),
                                });
                            }
                            st.bump_rev();
                        }
                        break;
                    }
                    HostWindowEvent::MouseWheel(delta) => {
                        let steps = (delta.abs() / 120).max(1) as f64;
                        let step = if delta > 0 { 5.0 * steps } else { -5.0 * steps };
                        adjust_volume_shared(&shared_host, &mpv_host, step);
                    }
                    HostWindowEvent::MouseMove(_, _) => {
                        if let Ok(mut st) = shared_host.lock() {
                            if st.osd_visible {
                                st.touch_activity();
                            } else if st.can_wake_on_mouse_move() {
                                st.set_osd_visible(true);
                            }
                        }
                    }
                    HostWindowEvent::LeftClick => {
                        // 仅当 Overlay 处于鼠标穿透模式时点击才会落到 Host 窗口，此时轻点画面即可唤醒控制栏
                        if let Ok(mut st) = shared_host.lock()
                            && !st.osd_visible
                        {
                            st.set_osd_visible(true);
                        }
                    }
                    HostWindowEvent::DoubleClick => {}
                }
            }
        })?;

    // 5. IPC 或独立调试模式
    if let (Some(pipe), Some(token)) = (args.pipe, args.token) {
        let shared_ipc = Arc::clone(&shared);
        let mpv_ipc = Arc::clone(&mpv);
        let host_ipc = host_handle.clone();
        thread::Builder::new()
            .name("beaver-player-ipc".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("创建 tokio runtime 失败");
                rt.block_on(run_ipc_loop(pipe, token, shared_ipc, mpv_ipc, host_ipc));
            })?;
    } else if let Some(media) = args.standalone {
        info!("独立调试模式加载媒体: {media}");
        if let Ok(mut st) = shared.lock() {
            st.title = media.clone();
            st.media_url = media.clone();
        }
        let _ = mpv.load_file(&media, 0.0, &[]);
    }

    // 6. 主线程运行 GPUI 透明 Overlay 窗口（无 Root 不透明背景，直接透出视频）
    let shared_ui = Arc::clone(&shared);
    let mpv_ui = Arc::clone(&mpv);
    let host_ui = host_handle.clone();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: point(px(0.), px(0.)),
                    size: size(px(1280.), px(720.)),
                })),
                titlebar: None,
                focus: false,
                show: true,
                kind: WindowKind::PopUp,
                is_movable: false,
                is_resizable: false,
                window_background: WindowBackgroundAppearance::Transparent,
                ..Default::default()
            };

            let shared_open = Arc::clone(&shared_ui);
            let mpv_open = Arc::clone(&mpv_ui);
            let host_open = host_ui.clone();

            let open_res = cx.open_window(options, move |window, cx| {
                if let Ok(raw) = window.window_handle()
                    && let Some(overlay_hwnd) = extract_hwnd_from_raw(raw.as_raw())
                {
                    if let Ok(mut st) = shared_open.lock() {
                        st.overlay_hwnd = overlay_hwnd;
                    }
                    // 延迟到当前 open_window 借用释放后再修改 Win32 样式与几何，防止同步 WM_MOVE/WM_SIZE 重入 App RefCell
                    let host_defer = host_open.clone();
                    cx.spawn(async move |_| {
                        attach_overlay_to_host(overlay_hwnd, host_hwnd);
                        host_defer.register_overlay_hwnd(overlay_hwnd);
                        info!("GPUI 透明 Overlay 已绑定到 Host: {overlay_hwnd:#x} -> {host_hwnd:#x}");
                    })
                    .detach();
                }
                cx.new(|cx| OverlayView::new(shared_open, mpv_open, host_open, cx))
            });

            open_res.detach_and_log_err(cx);
        });

    // 3 秒硬退出兜底看门狗：避免任何第三方驱动/D3D11/COM 退出阻塞导致僵尸进程
    let _ = thread::Builder::new()
        .name("beaver-exit-watchdog".into())
        .spawn(|| {
            thread::sleep(std::time::Duration::from_secs(3));
            std::process::exit(0);
        });

    // 先释放绑定到 host_hwnd 的 SMTC 与防休眠锁，再关闭 libmpv（此时 host_hwnd 仍存活供 D3D11 安全释放）
    if let Ok(mut st) = shared.lock() {
        st.smtc = None;
        st.wake_lock = None;
    }

    mpv.shutdown();
    if let Some(temp_dir) = shared
        .lock()
        .ok()
        .and_then(|st| st.temp_disk_cache_dir.clone())
        && let Ok(entries) = std::fs::read_dir(&temp_dir)
    {
        let mut removed = 0usize;
        for entry in entries.flatten() {
            let path = entry.path();
            let ok = if path.is_dir() {
                std::fs::remove_dir_all(&path).is_ok()
            } else {
                std::fs::remove_file(&path).is_ok()
            };
            if ok {
                removed += 1;
            }
        }
        info!(
            "磁盘缓存配额为 0 GB，已清理退出时的临时预加载缓存 {removed} 项 ({})",
            temp_dir.display()
        );
    }
    drop(host_win);
    info!("Beaver Player 正常退出");
    Ok(())
}
