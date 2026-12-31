use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use beaver_core::{
    MediaKind, OnlineSubtitleItem, PlaySessionPayload, PlaybackQuality, PlaybackStateSnapshot,
    ProgressReport, SubtitleStylePreset,
};
use beaver_ipc::{
    AppToPlayer, IpcEnvelope, IpcPipeServer, PlayerControlCommand, PlayerToApp,
    pipe_name_for_session,
};
use beaver_provider::{MediaProvider, RoutedProvider};
use beaver_storage::HistoryStore;
use beaver_sync::{ScrobbleAction, ScrobbleEvent, SyncService};
use tokio::sync::mpsc;
use tracing::{info, warn};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayerSessionStatus {
    Idle,
    Launching,
    Connected,
    StoppedNormal,
    /// 异常崩溃退出（隔离保护生效，主程序存活并保留断点）
    Crashed {
        exit_code: Option<i32>,
        resume_position_sec: u64,
        last_title: String,
    },
}

/// 来自独立播放器的跨进程联播动作请求
#[derive(Debug, Clone, PartialEq)]
pub enum SupervisorAction {
    EpisodeDelta(i32),
    EpisodeIndex(usize),
    SwitchRoute {
        route_id: String,
        resume_position_sec: f64,
    },
    SwitchQuality {
        quality: PlaybackQuality,
        resume_position_sec: f64,
    },
    PreloadNext,
    SearchOnlineSubtitles {
        query: String,
        lang: String,
    },
    DownloadOnlineSubtitle(OnlineSubtitleItem),
    FetchDanmaku {
        keyword: String,
        episode_num: Option<u32>,
    },
    PlayerStarted,
    PlayerExited,
    ScaleModeChanged(String),
    SubtitleSettingsChanged {
        active_preset: u8,
        presets: [SubtitleStylePreset; 2],
    },
    RequestTrickplayThumb {
        thumb_index: u32,
    },
}

/// 跨线程共享的主程序监控态
#[derive(Debug, Clone)]
pub struct SupervisorState {
    pub status: PlayerSessionStatus,
    pub active_session_id: Option<String>,
    pub player_pid: Option<u32>,
    pub mpv_version: u64,
    pub last_snapshot: PlaybackStateSnapshot,
    pub logs: VecDeque<String>,
    pub last_payload: Option<PlaySessionPayload>,
    /// 播放器请求切换剧集队列或热切线路
    pub pending_actions: VecDeque<SupervisorAction>,
}

impl Default for SupervisorState {
    fn default() -> Self {
        Self {
            status: PlayerSessionStatus::Idle,
            active_session_id: None,
            player_pid: None,
            mpv_version: 0,
            last_snapshot: PlaybackStateSnapshot::default(),
            logs: VecDeque::new(),
            last_payload: None,
            pending_actions: VecDeque::new(),
        }
    }
}

impl SupervisorState {
    pub fn push_log(&mut self, line: impl Into<String>) {
        if self.logs.len() >= 18 {
            self.logs.pop_front();
        }
        self.logs.push_back(line.into());
    }
}

/// 播放器双进程守护控制器（M1：支持进度节流回写 SQLite 与媒体服务器）
#[derive(Clone)]
pub struct PlayerSupervisor {
    pub state: Arc<Mutex<SupervisorState>>,
    cmd_tx: Arc<Mutex<Option<mpsc::UnboundedSender<AppToPlayer>>>>,
    active_child: Arc<Mutex<Option<Child>>>,
    history_store: Option<HistoryStore>,
    providers: Option<Arc<Mutex<HashMap<String, Arc<RoutedProvider>>>>>,
    runtime: Option<tokio::runtime::Handle>,
    sync_service: Option<SyncService>,
    sync_enabled: Arc<AtomicBool>,
    sync_threshold_pct: Arc<AtomicU8>,
}

impl PlayerSupervisor {
    pub fn new(
        history_store: Option<HistoryStore>,
        providers: Option<Arc<Mutex<HashMap<String, Arc<RoutedProvider>>>>>,
        runtime: Option<tokio::runtime::Handle>,
        sync_service: Option<SyncService>,
    ) -> Self {
        Self {
            state: Arc::new(Mutex::new(SupervisorState::default())),
            cmd_tx: Arc::new(Mutex::new(None)),
            active_child: Arc::new(Mutex::new(None)),
            history_store,
            providers,
            runtime,
            sync_service,
            sync_enabled: Arc::new(AtomicBool::new(true)),
            sync_threshold_pct: Arc::new(AtomicU8::new(85)),
        }
    }

    pub fn set_sync_prefs(&self, enabled: bool, threshold_pct: u8) {
        self.sync_enabled.store(enabled, Ordering::Relaxed);
        self.sync_threshold_pct
            .store(threshold_pct.clamp(50, 100), Ordering::Relaxed);
    }

    fn locate_player_exe() -> Option<PathBuf> {
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let sibling = dir.join("beaver-player.exe");
            if sibling.exists() {
                return Some(sibling);
            }
        }
        None
    }

    fn persist_and_report_progress(
        history: &Option<HistoryStore>,
        providers: &Option<Arc<Mutex<HashMap<String, Arc<RoutedProvider>>>>>,
        runtime: &Option<tokio::runtime::Handle>,
        sync_service: &Option<SyncService>,
        sync_enabled: bool,
        sync_threshold_pct: u8,
        payload: &PlaySessionPayload,
        snap: &PlaybackStateSnapshot,
        is_stopped: bool,
    ) {
        let (Some(server_id), Some(item_id)) = (&payload.server_id, &payload.item_id) else {
            return;
        };
        if payload.media_url.trim().is_empty() {
            return;
        }
        if let Some(store) = history {
            let _ = store.upsert_progress(
                server_id,
                item_id,
                None,
                &payload.title,
                snap.position_sec,
                snap.duration_sec,
            );
        }
        if let (Some(provs), Some(rt)) = (providers, runtime)
            && let Some(provider) = provs.lock().ok().and_then(|m| m.get(server_id).cloned())
        {
            let report = ProgressReport {
                item_id: item_id.clone(),
                media_source_id: payload.media_source_id.clone(),
                position_sec: snap.position_sec,
                duration_sec: snap.duration_sec,
                paused: snap.paused,
                is_stopped,
            };
            rt.spawn(async move {
                let _ = provider.report_progress(&report).await;
            });
        }
        if sync_enabled
            && let (Some(sync), Some(rt)) = (sync_service, runtime)
        {
            let pct = if snap.duration_sec > 1.0 {
                (snap.position_sec / snap.duration_sec) * 100.0
            } else {
                0.0
            };
            let action = if is_stopped {
                ScrobbleAction::Stop
            } else if snap.paused {
                ScrobbleAction::Pause
            } else {
                ScrobbleAction::Start
            };
            let ev = ScrobbleEvent {
                title: payload.title.clone(),
                kind: if payload.episodes.len() > 1 {
                    MediaKind::Episode
                } else {
                    MediaKind::Movie
                },
                year: None,
                tmdb_id: None,
                imdb_id: None,
                season: None,
                episode: if payload.episodes.len() > 1 {
                    Some((payload.current_episode_index + 1) as i32)
                } else {
                    None
                },
                progress_pct: pct,
                action,
            };
            let sync_c = sync.clone();
            rt.spawn(async move {
                let _ = sync_c.scrobble_all(&ev, sync_threshold_pct).await;
            });
        }
    }

    /// 拉起独立 `beaver-player.exe` 并建立 Named Pipe 双向守护通道，返回本次会话 ID
    pub fn launch(&self, mut payload: PlaySessionPayload) -> String {
        self.force_kill_internal();

        let session_id = Uuid::new_v4().to_string();
        let player_exe = match Self::locate_player_exe() {
            Some(p) => p,
            None => {
                if let Ok(mut st) = self.state.lock() {
                    st.push_log("错误：未找到同目录 beaver-player.exe，请先执行 cargo build --workspace");
                }
                return session_id;
            }
        };

        let auth_token = Uuid::new_v4().to_string();
        let pipe_name = pipe_name_for_session(&session_id);
        payload.session_id = session_id.clone();

        let (tx, mut rx) = mpsc::unbounded_channel::<AppToPlayer>();
        *self.cmd_tx.lock().unwrap() = Some(tx);

        {
            let mut st = self.state.lock().unwrap();
            st.status = PlayerSessionStatus::Launching;
            st.active_session_id = Some(session_id.clone());
            st.player_pid = None;
            st.mpv_version = 0;
            st.last_payload = Some(payload.clone());
            st.push_log(format!("正在创建命名管道并拉起播放器: {}", player_exe.display()));
        }

        let state_arc = Arc::clone(&self.state);
        let child_slot = Arc::clone(&self.active_child);
        let history_opt = self.history_store.clone();
        let providers_opt = self.providers.clone();
        let runtime_opt = self.runtime.clone();
        let sync_opt = self.sync_service.clone();
        let sync_en_flag = Arc::clone(&self.sync_enabled);
        let sync_th_flag = Arc::clone(&self.sync_threshold_pct);
        let thread_session_id = session_id.clone();

        thread::Builder::new()
            .name("beaver-supervisor".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("创建 supervisor tokio runtime 失败");

                rt.block_on(async move {
                    let server = match IpcPipeServer::bind(&pipe_name, &auth_token) {
                        Ok(s) => s,
                        Err(e) => {
                            let mut st = state_arc.lock().unwrap();
                            st.status = PlayerSessionStatus::Idle;
                            st.push_log(format!("绑定 IPC 管道失败: {e}"));
                            return;
                        }
                    };

                    let mut cmd = Command::new(&player_exe);
                    #[cfg(target_os = "windows")]
                    {
                        use std::os::windows::process::CommandExt;
                        cmd.creation_flags(0x0800_0000);
                    }
                    cmd.arg("--pipe")
                        .arg(&pipe_name)
                        .arg("--token")
                        .arg(&auth_token)
                        .arg("--vo")
                        .arg(payload.vo_driver.mpv_vo())
                        .arg("--gpu-api")
                        .arg(payload.video_backend.mpv_gpu_api());
                    if let Some(ref adapter) = payload.d3d11_adapter
                        && !adapter.trim().is_empty()
                    {
                        cmd.arg("--d3d11-adapter").arg(adapter.trim());
                    }
                    if let Some(ref conf) = payload.mpv_conf_path
                        && !conf.trim().is_empty()
                    {
                        cmd.arg("--mpv-conf").arg(conf.trim());
                    }
                    if let Some(ref iconf) = payload.mpv_input_conf_path
                        && !iconf.trim().is_empty()
                    {
                        cmd.arg("--input-conf").arg(iconf.trim());
                    }
                    if let Some(ref logf) = payload.mpv_log_path
                        && !logf.trim().is_empty()
                    {
                        cmd.arg("--mpv-log-file").arg(logf.trim());
                    }
                    if payload.start_fullscreen {
                        cmd.arg("--start-fullscreen");
                    }
                    let child = match cmd.spawn()
                    {
                        Ok(c) => c,
                        Err(e) => {
                            let mut st = state_arc.lock().unwrap();
                            st.status = PlayerSessionStatus::Idle;
                            st.push_log(format!("启动 beaver-player 失败: {e}"));
                            return;
                        }
                    };

                    let pid = child.id();
                    {
                        let mut st = state_arc.lock().unwrap();
                        st.player_pid = Some(pid);
                        st.pending_actions.push_back(SupervisorAction::PlayerStarted);
                        st.push_log(format!("已拉起 beaver-player (PID={pid})，等待握手..."));
                    }
                    *child_slot.lock().unwrap() = Some(child);

                    let (mut ipc_rx, mut ipc_tx, peer_pid, api_ver) =
                        match server.accept_and_handshake().await {
                            Ok(res) => res,
                            Err(e) => {
                                warn!("播放器握手失败: {e}");
                                let mut st = state_arc.lock().unwrap();
                                st.status = PlayerSessionStatus::Crashed {
                                    exit_code: None,
                                    resume_position_sec: payload.start_position_sec as u64,
                                    last_title: payload.title.clone(),
                                };
                                st.push_log(format!("IPC 握手失败: {e}"));
                                return;
                            }
                        };

                    {
                        let mut st = state_arc.lock().unwrap();
                        st.status = PlayerSessionStatus::Connected;
                        st.player_pid = Some(peer_pid);
                        st.push_log(format!("握手成功！PID={peer_pid}, IPC v{api_ver}，正在下发 PlayLoad"));
                    }

                    // 握手完成前若已并行解析出直链或收到中止指令，优先合并下发避免先发空载荷
                    let mut initial_payload = payload.clone();
                    let mut queued_msgs: Vec<AppToPlayer> = Vec::new();
                    let mut aborted_before_loop = false;
                    while let Ok(pending) = rx.try_recv() {
                        match pending {
                            AppToPlayer::PlayLoad(next_p) => {
                                initial_payload = next_p;
                            }
                            AppToPlayer::Control(PlayerControlCommand::Shutdown) => {
                                aborted_before_loop = true;
                                queued_msgs.push(AppToPlayer::Control(
                                    PlayerControlCommand::Shutdown,
                                ));
                            }
                            other => queued_msgs.push(other),
                        }
                    }

                    if !aborted_before_loop
                        && let Err(e) = ipc_tx
                            .send(&IpcEnvelope::request(
                                1,
                                AppToPlayer::PlayLoad(initial_payload.clone()),
                            ))
                            .await
                    {
                        let mut st = state_arc.lock().unwrap();
                        st.push_log(format!("发送 PlayLoad 失败: {e}"));
                        return;
                    }

                    let mut current_payload = initial_payload;
                    let mut normal_stop = aborted_before_loop;
                    for pending in queued_msgs {
                        if ipc_tx.send(&IpcEnvelope::notification(pending)).await.is_err() {
                            break;
                        }
                    }
                    let mut last_reported = Instant::now();
                    if !aborted_before_loop {
                    loop {
                        tokio::select! {
                            Some(cmd) = rx.recv() => {
                                if let AppToPlayer::PlayLoad(ref next_p) = cmd {
                                    current_payload = next_p.clone();
                                } else if matches!(cmd, AppToPlayer::Control(PlayerControlCommand::Shutdown)) {
                                    normal_stop = true;
                                }
                                if ipc_tx.send(&IpcEnvelope::notification(cmd)).await.is_err() {
                                    break;
                                }
                            }
                            msg = ipc_rx.recv() => {
                                match msg {
                                    Ok(env) => match env.payload {
                                        PlayerToApp::Ready { mpv_version } => {
                                            let mut st = state_arc.lock().unwrap();
                                            st.mpv_version = mpv_version;
                                            st.push_log(format!(
                                                "播放器就绪: libmpv API {}.{}",
                                                mpv_version >> 16,
                                                mpv_version & 0xFFFF
                                            ));
                                        }
                                        PlayerToApp::ProgressTick(snap) => {
                                            if last_reported.elapsed() >= Duration::from_secs(10) {
                                                last_reported = Instant::now();
                                                Self::persist_and_report_progress(
                                                    &history_opt,
                                                    &providers_opt,
                                                    &runtime_opt,
                                                    &sync_opt,
                                                    sync_en_flag.load(Ordering::Relaxed),
                                                    sync_th_flag.load(Ordering::Relaxed),
                                                    &current_payload,
                                                    &snap,
                                                    false,
                                                );
                                            }
                                            let mut st = state_arc.lock().unwrap();
                                            st.last_snapshot = snap;
                                        }
                                        PlayerToApp::PlayerError { code, message } => {
                                            let mut st = state_arc.lock().unwrap();
                                            st.push_log(format!("播放器报错 [{code}]: {message}"));
                                        }
                                        PlayerToApp::PlaybackStopped { final_position_sec, reason } => {
                                            normal_stop = true;
                                            let mut final_snap = state_arc.lock().unwrap().last_snapshot.clone();
                                            final_snap.position_sec = final_position_sec;
                                            Self::persist_and_report_progress(
                                                &history_opt,
                                                &providers_opt,
                                                &runtime_opt,
                                                &sync_opt,
                                                sync_en_flag.load(Ordering::Relaxed),
                                                sync_th_flag.load(Ordering::Relaxed),
                                                &current_payload,
                                                &final_snap,
                                                true,
                                            );
                                            let mut st = state_arc.lock().unwrap();
                                            st.last_snapshot.position_sec = final_position_sec;
                                            st.push_log(format!("播放器正常退出 ({reason})，进度={final_position_sec:.1}s"));
                                            break;
                                        }
                                        PlayerToApp::RequestPrevEpisode => {
                                            if let Ok(mut st) = state_arc.lock() {
                                                st.pending_actions
                                                    .push_back(SupervisorAction::EpisodeDelta(-1));
                                            }
                                        }
                                        PlayerToApp::RequestNextEpisode => {
                                            if let Ok(mut st) = state_arc.lock() {
                                                st.pending_actions
                                                    .push_back(SupervisorAction::EpisodeDelta(1));
                                            }
                                        }
                                        PlayerToApp::RequestEpisodeIndex(idx) => {
                                            if let Ok(mut st) = state_arc.lock() {
                                                st.pending_actions
                                                    .push_back(SupervisorAction::EpisodeIndex(idx));
                                            }
                                        }
                                        PlayerToApp::RequestSwitchRoute {
                                            route_id,
                                            resume_position_sec,
                                        } => {
                                            if let Ok(mut st) = state_arc.lock() {
                                                st.pending_actions.push_back(
                                                    SupervisorAction::SwitchRoute {
                                                        route_id,
                                                        resume_position_sec,
                                                    },
                                                );
                                            }
                                        }
                                        PlayerToApp::RequestSwitchQuality {
                                            quality,
                                            resume_position_sec,
                                        } => {
                                            if let Ok(mut st) = state_arc.lock() {
                                                st.pending_actions.push_back(
                                                    SupervisorAction::SwitchQuality {
                                                        quality,
                                                        resume_position_sec,
                                                    },
                                                );
                                            }
                                        }
                                        PlayerToApp::RequestPreloadNext => {
                                            if let Ok(mut st) = state_arc.lock() {
                                                st.pending_actions
                                                    .push_back(SupervisorAction::PreloadNext);
                                            }
                                        }
                                        PlayerToApp::SearchOnlineSubtitles { query, lang } => {
                                            if let Ok(mut st) = state_arc.lock() {
                                                st.pending_actions.push_back(
                                                    SupervisorAction::SearchOnlineSubtitles {
                                                        query,
                                                        lang,
                                                    },
                                                );
                                            }
                                        }
                                        PlayerToApp::DownloadOnlineSubtitle(item) => {
                                            if let Ok(mut st) = state_arc.lock() {
                                                st.pending_actions.push_back(
                                                    SupervisorAction::DownloadOnlineSubtitle(item),
                                                );
                                            }
                                        }
                                        PlayerToApp::FetchDanmaku {
                                            keyword,
                                            episode_num,
                                        } => {
                                            if let Ok(mut st) = state_arc.lock() {
                                                st.pending_actions.push_back(
                                                    SupervisorAction::FetchDanmaku {
                                                        keyword,
                                                        episode_num,
                                                    },
                                                );
                                            }
                                        }
                                        PlayerToApp::ScaleModeChanged(mode) => {
                                            if let Ok(mut st) = state_arc.lock() {
                                                st.pending_actions
                                                    .push_back(SupervisorAction::ScaleModeChanged(mode));
                                            }
                                        }
                                        PlayerToApp::SubtitleSettingsChanged {
                                            active_preset,
                                            presets,
                                        } => {
                                            if let Ok(mut st) = state_arc.lock() {
                                                st.pending_actions.push_back(
                                                    SupervisorAction::SubtitleSettingsChanged {
                                                        active_preset,
                                                        presets,
                                                    },
                                                );
                                            }
                                        }
                                        PlayerToApp::RequestTrickplayThumb { thumb_index } => {
                                            if let Ok(mut st) = state_arc.lock() {
                                                st.pending_actions.push_back(
                                                    SupervisorAction::RequestTrickplayThumb {
                                                        thumb_index,
                                                    },
                                                );
                                            }
                                        }
                                        PlayerToApp::Pong => {
                                            let mut st = state_arc.lock().unwrap();
                                            st.push_log("收到播放器 Pong 心跳");
                                        }
                                        PlayerToApp::Handshake { .. } => {}
                                    },
                                    Err(e) => {
                                        info!("播放器 IPC 断开: {e}");
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    }

                    // 先释放 child_slot 锁再带超时轮询子进程退出，杜绝持锁阻塞 launch()/force_kill_internal()
                    let child_opt = child_slot.lock().ok().and_then(|mut g| g.take());
                    let exit_code = if let Some(mut c) = child_opt {
                        let deadline = Instant::now() + Duration::from_millis(2500);
                        loop {
                            match c.try_wait() {
                                Ok(Some(status)) => break status.code(),
                                Ok(None) if Instant::now() < deadline => {
                                    tokio::time::sleep(Duration::from_millis(40)).await;
                                }
                                Ok(None) => {
                                    warn!("播放器进程未在 2.5s 内退出，执行强制结束");
                                    let _ = c.kill();
                                    break c.wait().ok().and_then(|s| s.code());
                                }
                                Err(_) => break None,
                            }
                        }
                    } else {
                        None
                    };

                    let mut st = state_arc.lock().unwrap();
                    let still_owner =
                        st.active_session_id.as_deref() == Some(thread_session_id.as_str());
                    if still_owner {
                        st.active_session_id = None;
                        st.player_pid = None;
                        st.pending_actions.push_back(SupervisorAction::PlayerExited);
                        if normal_stop || exit_code == Some(0) {
                            st.status = PlayerSessionStatus::StoppedNormal;
                            st.push_log("会话已正常结束".to_string());
                        } else {
                            let resume_sec = st.last_snapshot.position_sec.max(0.0) as u64;
                            let title = st
                                .last_payload
                                .as_ref()
                                .map(|p| p.title.clone())
                                .unwrap_or_else(|| "未知媒体".into());
                            st.status = PlayerSessionStatus::Crashed {
                                exit_code,
                                resume_position_sec: resume_sec,
                                last_title: title,
                            };
                            st.push_log(format!(
                                "⚠ 检测到播放器异常退出 (exit={exit_code:?})！主程序已隔离保护，断点已保存于 {resume_sec}s"
                            ));
                        }
                    }
                });
            })
            .expect("启动 supervisor 线程失败");
        session_id
    }

    pub fn current_session_id(&self) -> Option<String> {
        self.state
            .lock()
            .ok()
            .and_then(|st| st.active_session_id.clone())
    }

    /// 仅当目标会话仍为当前活跃会话时才下发 `PlayLoad`，避免异步解析竞态覆盖新片
    pub fn send_playload_for_session(
        &self,
        session_id: Option<&str>,
        mut payload: PlaySessionPayload,
    ) -> bool {
        if let Ok(mut st) = self.state.lock() {
            if let Some(expected) = session_id
                && st.active_session_id.as_deref() != Some(expected)
            {
                return false;
            }
            if let Some(active) = st.active_session_id.clone() {
                payload.session_id = active;
            }
            st.last_payload = Some(payload.clone());
            st.push_log(format!("同窗切换/更新播放载荷: {}", payload.title));
        } else {
            return false;
        }
        self.send_app_message_for_session(session_id, AppToPlayer::PlayLoad(payload))
    }

    /// 向已连接的独立播放器下发任意 IPC 消息（弹幕池、字幕搜索结果、热挂字幕等）
    pub fn send_app_message(&self, msg: AppToPlayer) {
        let _ = self.send_app_message_for_session(None, msg);
    }

    /// 仅当目标会话仍为当前活跃会话时下发 IPC 消息
    pub fn send_app_message_for_session(
        &self,
        session_id: Option<&str>,
        msg: AppToPlayer,
    ) -> bool {
        if let Some(expected) = session_id
            && self.current_session_id().as_deref() != Some(expected)
        {
            return false;
        }
        if let Ok(guard) = self.cmd_tx.lock()
            && let Some(tx) = guard.as_ref()
        {
            return tx.send(msg).is_ok();
        }
        false
    }

    /// 解析失败或剧集为空时安静关闭指定播放器会话（不触发崩溃恢复横幅）
    pub fn abort_session(&self, session_id: Option<&str>) {
        let _ = self.send_app_message_for_session(
            session_id,
            AppToPlayer::Control(PlayerControlCommand::Shutdown),
        );
    }

    /// 排空来自播放器的选集切换与线路热切动作请求
    pub fn drain_actions(&self) -> Vec<SupervisorAction> {
        if let Ok(mut st) = self.state.lock() {
            st.pending_actions.drain(..).collect()
        } else {
            Vec::new()
        }
    }

    fn force_kill_internal(&self) {
        let taken = self.active_child.lock().ok().and_then(|mut g| g.take());
        if let Some(mut c) = taken {
            // 在独立后台线程执行 kill() + wait()，确保主程序 UI 线程零阻塞
            let _ = thread::Builder::new()
                .name("beaver-kill-child".into())
                .spawn(move || {
                    let _ = c.kill();
                    let _ = c.wait();
                });
        }
    }
}
