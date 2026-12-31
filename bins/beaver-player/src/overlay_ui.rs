use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use beaver_core::{
    Anime4kPreset, ChapterInfo, HdrMode, OnlineSubtitleItem, PlayEpisodeSummary, PlayRouteOption,
    PlaybackQuality, PlaybackStateSnapshot, SkipMarkerMode, SkipSegment, SkipSegmentKind,
    SubAssOverride, SubtitleStylePreset, TrickplayInfo,
};
use beaver_danmaku::{DanmakuComment, DanmakuFilterConfig, DanmakuMode};
use beaver_ipc::{AppToPlayer, IpcEnvelope, IpcPipeClient, PlayerControlCommand, PlayerToApp};
use beaver_mpv::{MpvPlayer, MpvTrack, MpvTrackKind, VideoScaleMode, find_shader_dir};
use beaver_win32::{
    HostWindowHandle, SmtcController, WakeLock, client_rect_in_screen, cursor_pos_screen,
    detach_overlay_from_host, is_cursor_over_window_tree, is_left_mouse_down,
    set_overlay_click_through, window_rect_screen,
};
use gpui_kit::assets::IconName;
use gpui_kit::*;
use tokio::sync::mpsc::UnboundedSender;
use tracing::{info, warn};

use crate::danmaku::DanmakuEngine;

// ─────────────────────────────────────────────────────────────────────────────
// Google TV (Material You Dark) 影院播放器视觉令牌（与 beaver-ui-kit 保持一致）
// ─────────────────────────────────────────────────────────────────────────────
#[allow(dead_code)]
const GTV_CANVAS_RGBA: u32 = 0x0E0F_12FF;
#[allow(dead_code)]
const GTV_SURFACE_RGBA: u32 = 0x1719_1EFF;
#[allow(dead_code)]
const GTV_SURFACE_ALT_RGBA: u32 = 0x1E21_28FF;
const GTV_PILL_WHITE_RGBA: u32 = 0xF1F3_F4FF;
const GTV_INK_DARK_RGBA: u32 = 0x0E0F_12FF;
const GTV_TEXT_PRIMARY_RGBA: u32 = 0xF1F3_F4FF;
const GTV_TEXT_SECONDARY_RGBA: u32 = 0x9AA0_A6FF;

const SCRUB_PAD_X: f32 = 36.0;
const TOAST_DURATION: Duration = Duration::from_millis(2500);
const WAKE_COOLDOWN: Duration = Duration::from_millis(350);
const WAKE_MIN_MOVE_PX: i32 = 6;
const DRAG_THRESHOLD_PX: i32 = 6;
const MAX_VOLUME_PCT: f64 = 200.0;

const SPEED_PRESETS: &[f64] = &[0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

/// 快捷设置弹窗类别
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlayerPopover {
    Episodes,
    Audio,
    Subtitles,
    Speed,
    Danmaku,
    Settings,
}

/// HillsLite 风格「设置」二级菜单页
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum PlayerSettingsPage {
    #[default]
    Root,
    Quality,
    ScaleMode,
    Anime4k,
    HdrAndRoutes,
    Subtitles,
    Danmaku,
}

/// 播放器内「字幕设置」5 条可拖动滑块标识
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubSliderKind {
    FontSize,
    Pos,
    BorderSize,
    ShadowOffset,
    ScalePct,
}

impl SubSliderKind {
    fn index(self) -> usize {
        match self {
            Self::FontSize => 0,
            Self::Pos => 1,
            Self::BorderSize => 2,
            Self::ShadowOffset => 3,
            Self::ScalePct => 4,
        }
    }

    fn bounds(self) -> (f32, f32, f32) {
        match self {
            Self::FontSize => (16.0, 100.0, 1.0),
            Self::Pos => (0.0, 150.0, 1.0),
            Self::BorderSize => (0.0, 10.0, 1.0),
            Self::ShadowOffset => (0.0, 10.0, 1.0),
            Self::ScalePct => (50.0, 250.0, 10.0),
        }
    }
}

/// 播放器内「字幕设置」下拉弹出菜单标识
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubDropdownKind {
    Font,
    AssOverride,
}

/// 收集系统已安装字体（置顶 `sans-serif` 与常见中文字体，避免每次打开重复枚举）
fn collect_subtitle_fonts(cx: &App) -> Vec<String> {
    const PREFERRED: &[&str] = &[
        "Microsoft YaHei UI",
        "Microsoft YaHei",
        "Noto Sans CJK SC",
        "Source Han Sans SC",
        "HarmonyOS Sans SC",
        "MiSans",
        "PingFang SC",
        "Sarasa Gothic SC",
        "SimHei",
        "SimSun",
        "KaiTi",
        "Segoe UI",
        "Arial",
    ];
    let raw = cx.text_system().all_font_names();
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::with_capacity(raw.len() + 1);
    out.push("sans-serif".to_string());
    seen.insert("sans-serif".to_string());

    for &pref in PREFERRED {
        if let Some(found) = raw.iter().find(|n| n.eq_ignore_ascii_case(pref))
            && seen.insert(found.to_ascii_lowercase())
        {
            out.push(found.clone());
        }
    }
    let mut rest: Vec<String> = raw
        .into_iter()
        .filter(|n| !n.trim().is_empty() && !n.starts_with('@'))
        .collect();
    rest.sort_by_key(|a| a.to_ascii_lowercase());
    for name in rest {
        if seen.insert(name.to_ascii_lowercase()) {
            out.push(name);
        }
    }
    out
}

/// 播放器跨线程共享运行时状态
pub struct PlayerSharedState {
    pub title: String,
    pub media_url: String,
    pub position_sec: f64,
    pub duration_sec: f64,
    pub paused: bool,
    pub speed: f64,
    pub volume: f64,
    pub muted: bool,
    pub buffering: bool,
    pub loading_media: bool,
    pub spin_started_at: Instant,
    pub fullscreen: bool,
    pub maximized: bool,
    pub pip: bool,
    pub osd_visible: bool,
    pub hdr_mode: HdrMode,
    pub playback_quality: PlaybackQuality,
    pub is_transcoding: bool,
    pub anime4k_preset: Anime4kPreset,
    pub active_shader_count: usize,
    pub overlay_hwnd: isize,
    pub mpv_version: u64,
    pub danmaku: DanmakuEngine,
    pub should_quit: bool,
    pub last_error: Option<String>,
    pub wake_lock: Option<WakeLock>,
    pub smtc: Option<Arc<SmtcController>>,
    /// 剧集联播与 M2.1/M2.2 轨道/线路/跳过段/Trickplay/在线字幕上下文
    pub has_prev_episode: bool,
    pub has_next_episode: bool,
    pub episode_hint: Option<String>,
    pub tracks: Vec<MpvTrack>,
    /// 详情页预选音轨/字幕（仅在对应轨道就绪后应用一次并消费清空）
    pub pending_audio_track: Option<i64>,
    pub pending_subtitle_track: Option<i64>,
    pub pending_subtitle_title: Option<String>,
    pub pending_secondary_subtitle_track: Option<i64>,
    pub pending_secondary_subtitle_title: Option<String>,
    pub pending_audio_lang: Option<String>,
    pub pending_subtitle_lang: Option<String>,
    pub pending_secondary_subtitle_lang: Option<String>,
    pub episodes: Vec<PlayEpisodeSummary>,
    pub current_episode_index: usize,
    pub skip_segments: Vec<SkipSegment>,
    pub cache_time_sec: f64,
    pub cache_speed_bps: u64,
    pub chapters: Vec<ChapterInfo>,
    pub routes: Vec<PlayRouteOption>,
    pub trickplay: Option<TrickplayInfo>,
    pub show_trickplay: bool,
    pub show_chapters: bool,
    pub trickplay_thumbs: HashMap<u32, PathBuf>,
    pub trickplay_requested: HashSet<u32>,
    pub input_conf_path: Option<PathBuf>,
    pub preload_next_episode: bool,
    pub preload_requested_for_session: bool,
    /// 当磁盘缓存配额为 0 且开启预加载时，记录本次临时缓存目录以便播放器退出后清理
    pub temp_disk_cache_dir: Option<std::path::PathBuf>,
    pub online_subtitles: Vec<OnlineSubtitleItem>,
    pub online_sub_loading: bool,
    pub online_sub_error: Option<String>,
    /// M2.1 字幕与播放器偏好
    pub sub_delay_sec: f64,
    pub sub_scale: f64,
    pub protect_ass_effects: bool,
    pub subtitle_active_preset: u8,
    pub subtitle_presets: [SubtitleStylePreset; 2],
    pub scale_mode: VideoScaleMode,
    pub skip_mode: SkipMarkerMode,
    /// 当前剧集已自动跳过过的片段起点（防止用户手动拖回后循环跳转）
    pub auto_skipped_starts: Vec<f64>,
    pub osd_auto_hide_sec: u8,
    pub click_canvas_pause: bool,
    pub prevent_sleep: bool,
    /// 顶部居中轻提示（2.5 秒自动消失）
    pub toast: Option<(String, Instant)>,
    /// 最近用户交互时间戳（用于自动隐藏顶栏与底栏）
    pub last_activity_at: Instant,
    /// OSD 进入隐藏态的时刻与当时鼠标屏幕坐标（过滤合成 WM_MOUSEMOVE 抖动）
    pub osd_hidden_at: Option<Instant>,
    pub hidden_cursor_pos: Option<(i32, i32)>,
    /// 异步向 IPC 循环发送上行事件（例如请求上一集/下一集）
    pub ipc_event_tx: Option<UnboundedSender<PlayerToApp>>,
    /// 跨线程状态版本号：后台线程变更后自增，驱动暂停态 Overlay 及时重绘
    pub state_rev: u64,
}

impl PlayerSharedState {
    pub fn new() -> Self {
        Self {
            title: "Beaver Player".to_string(),
            media_url: String::new(),
            position_sec: 0.0,
            duration_sec: 0.0,
            paused: false,
            speed: 1.0,
            volume: 100.0,
            muted: false,
            buffering: false,
            loading_media: true,
            spin_started_at: Instant::now(),
            fullscreen: false,
            maximized: false,
            pip: false,
            osd_visible: true,
            hdr_mode: HdrMode::AutoPassthrough,
            playback_quality: PlaybackQuality::Original,
            is_transcoding: false,
            anime4k_preset: Anime4kPreset::Off,
            active_shader_count: 0,
            overlay_hwnd: 0,
            mpv_version: 0,
            danmaku: DanmakuEngine::new(),
            should_quit: false,
            last_error: None,
            wake_lock: None,
            smtc: None,
            has_prev_episode: false,
            has_next_episode: false,
            episode_hint: None,
            tracks: Vec::new(),
            pending_audio_track: None,
            pending_subtitle_track: None,
            pending_subtitle_title: None,
            pending_secondary_subtitle_track: None,
            pending_secondary_subtitle_title: None,
            pending_audio_lang: None,
            pending_subtitle_lang: None,
            pending_secondary_subtitle_lang: None,
            episodes: Vec::new(),
            current_episode_index: 0,
            skip_segments: Vec::new(),
            cache_time_sec: 0.0,
            cache_speed_bps: 0,
            chapters: Vec::new(),
            routes: Vec::new(),
            trickplay: None,
            show_trickplay: true,
            show_chapters: true,
            trickplay_thumbs: HashMap::new(),
            trickplay_requested: HashSet::new(),
            input_conf_path: None,
            preload_next_episode: true,
            preload_requested_for_session: false,
            temp_disk_cache_dir: None,
            online_subtitles: Vec::new(),
            online_sub_loading: false,
            online_sub_error: None,
            sub_delay_sec: 0.0,
            sub_scale: 1.0,
            protect_ass_effects: true,
            subtitle_active_preset: 0,
            subtitle_presets: [SubtitleStylePreset::default(), SubtitleStylePreset::default()],
            scale_mode: VideoScaleMode::Fit,
            skip_mode: SkipMarkerMode::Manual,
            auto_skipped_starts: Vec::new(),
            osd_auto_hide_sec: 3,
            click_canvas_pause: true,
            prevent_sleep: true,
            toast: None,
            last_activity_at: Instant::now(),
            osd_hidden_at: None,
            hidden_cursor_pos: None,
            ipc_event_tx: None,
            state_rev: 0,
        }
    }

    pub fn active_subtitle_preset_index(&self) -> usize {
        (self.subtitle_active_preset as usize).min(1)
    }

    pub fn active_subtitle_preset(&self) -> &SubtitleStylePreset {
        &self.subtitle_presets[self.active_subtitle_preset_index()]
    }

    pub fn active_subtitle_preset_mut(&mut self) -> &mut SubtitleStylePreset {
        let idx = self.active_subtitle_preset_index();
        &mut self.subtitle_presets[idx]
    }

    pub fn notify_subtitle_settings_changed(&self) {
        if let Some(tx) = &self.ipc_event_tx {
            let _ = tx.send(PlayerToApp::SubtitleSettingsChanged {
                active_preset: self.subtitle_active_preset.min(1),
                presets: self.subtitle_presets.clone(),
            });
        }
    }

    pub fn bump_rev(&mut self) {
        self.state_rev = self.state_rev.wrapping_add(1);
    }

    pub fn touch_activity(&mut self) {
        self.last_activity_at = Instant::now();
    }

    pub fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
        self.bump_rev();
    }

    pub fn active_skip_segment(&self, pos: f64) -> Option<SkipSegment> {
        self.skip_segments
            .iter()
            .find(|seg| pos >= seg.start_sec && pos < (seg.end_sec - 0.5))
            .cloned()
    }

    /// 隐藏态下判断鼠标移动是否足够真实以重新唤醒 OSD
    pub fn can_wake_on_mouse_move(&self) -> bool {
        let cooled_down = self
            .osd_hidden_at
            .map(|t| t.elapsed() >= WAKE_COOLDOWN)
            .unwrap_or(true);
        if !cooled_down {
            return false;
        }
        match (self.hidden_cursor_pos, cursor_pos_screen()) {
            (Some((hx, hy)), Some((cx, cy))) => (cx - hx).abs() + (cy - hy).abs() >= WAKE_MIN_MOVE_PX,
            _ => true,
        }
    }

    pub fn snapshot(&self) -> PlaybackStateSnapshot {
        PlaybackStateSnapshot {
            position_sec: self.position_sec,
            duration_sec: self.duration_sec,
            paused: self.paused,
            speed: self.speed,
            buffering: self.buffering,
            fullscreen: self.fullscreen,
            osd_visible: self.osd_visible,
            fps: self.danmaku.current_fps,
            active_shader_count: self.active_shader_count,
            danmaku_count: self.danmaku.active_count(),
        }
    }

    pub fn set_osd_visible(&mut self, visible: bool) {
        if visible {
            self.osd_visible = true;
            self.osd_hidden_at = None;
            self.hidden_cursor_pos = None;
            self.touch_activity();
        } else {
            self.osd_visible = false;
            self.osd_hidden_at = Some(Instant::now());
            self.hidden_cursor_pos = cursor_pos_screen();
        }
        if self.overlay_hwnd != 0 {
            set_overlay_click_through(self.overlay_hwnd, !visible);
        }
        self.bump_rev();
    }

    pub fn request_episode_delta(&mut self, delta: i32) {
        let ev = if delta < 0 {
            if !self.has_prev_episode {
                return;
            }
            PlayerToApp::RequestPrevEpisode
        } else {
            if !self.has_next_episode {
                return;
            }
            PlayerToApp::RequestNextEpisode
        };
        if let Some(tx) = &self.ipc_event_tx {
            let _ = tx.send(ev);
        }
        self.touch_activity();
        self.bump_rev();
    }

    pub fn request_episode_index(&mut self, idx: usize) {
        if idx >= self.episodes.len() || idx == self.current_episode_index {
            return;
        }
        if let Some(tx) = &self.ipc_event_tx {
            let _ = tx.send(PlayerToApp::RequestEpisodeIndex(idx));
        }
        self.touch_activity();
        self.bump_rev();
    }

    pub fn request_switch_route(&mut self, route_id: String, resume_position_sec: f64) {
        if let Some(tx) = &self.ipc_event_tx {
            let _ = tx.send(PlayerToApp::RequestSwitchRoute {
                route_id,
                resume_position_sec,
            });
        }
        self.set_toast("正在热切播放线路...");
        self.touch_activity();
        self.bump_rev();
    }

    pub fn request_switch_quality(&mut self, quality: PlaybackQuality, resume_position_sec: f64) {
        if let Some(tx) = &self.ipc_event_tx {
            let _ = tx.send(PlayerToApp::RequestSwitchQuality {
                quality,
                resume_position_sec,
            });
        }
        self.set_toast(format!("正在切换画质: {}", quality.display_name()));
        self.touch_activity();
        self.bump_rev();
    }

    pub fn request_search_online_subtitles(&mut self, lang: &str) {
        self.online_sub_loading = true;
        self.online_sub_error = None;
        if let Some(tx) = &self.ipc_event_tx {
            let _ = tx.send(PlayerToApp::SearchOnlineSubtitles {
                query: self.title.clone(),
                lang: lang.to_string(),
            });
        }
        self.touch_activity();
        self.bump_rev();
    }

    pub fn request_download_online_subtitle(&mut self, item: OnlineSubtitleItem) {
        if let Some(tx) = &self.ipc_event_tx {
            let _ = tx.send(PlayerToApp::DownloadOnlineSubtitle(item));
        }
        self.set_toast("正在下载并热加载字幕...");
        self.touch_activity();
        self.bump_rev();
    }

    pub fn request_fetch_danmaku(&mut self) {
        if let Some(tx) = &self.ipc_event_tx {
            let _ = tx.send(PlayerToApp::FetchDanmaku {
                keyword: self.title.clone(),
                episode_num: None,
            });
        }
        self.set_toast("正在刷新弹幕池...");
        self.touch_activity();
        self.bump_rev();
    }

    pub fn request_trickplay_thumb(&mut self, thumb_index: u32) {
        if self.trickplay_thumbs.contains_key(&thumb_index)
            || !self.trickplay_requested.insert(thumb_index)
        {
            return;
        }
        if let Some(tx) = &self.ipc_event_tx {
            let _ = tx.send(PlayerToApp::RequestTrickplayThumb { thumb_index });
        }
    }

    pub fn notify_scale_mode_changed(&self, mode: VideoScaleMode) {
        if let Some(tx) = &self.ipc_event_tx {
            let _ = tx.send(PlayerToApp::ScaleModeChanged(mode.as_str().to_string()));
        }
    }
}

/// 解析用户自定义 `input.conf` 中的快捷键绑定（忽略注释与空行，规范化小写键名）
fn load_custom_keybinds(path: Option<&PathBuf>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(p) = path else {
        return map;
    };
    let Ok(text) = std::fs::read_to_string(p) else {
        return map;
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((key, rest)) = trimmed.split_once(char::is_whitespace) else {
            continue;
        };
        let cmd = rest.trim();
        if cmd.is_empty() || cmd.starts_with('#') {
            continue;
        }
        // 剥离行尾注释
        let cmd = cmd.split('#').next().unwrap_or("").trim();
        if !cmd.is_empty() {
            map.insert(key.trim().to_ascii_lowercase(), cmd.to_string());
        }
    }
    map
}

/// 将缓冲速率（字节/秒）格式化为紧凑可读文本（与右上角速度显示一致）
fn format_cache_speed(bps: u64) -> String {
    if bps == 0 {
        "0 KB/s".to_string()
    } else if bps >= 1_048_576 {
        format!("{:.1} MB/s", bps as f64 / 1_048_576.0)
    } else if bps >= 100 * 1024 {
        format!("{:.0} KB/s", bps as f64 / 1024.0)
    } else if bps >= 1024 {
        format!("{:.1} KB/s", bps as f64 / 1024.0)
    } else {
        format!("{bps} B/s")
    }
}

/// 计算滚轮/按键调节后的目标音量：跨越 100% 边界时先吸附停顿在 100%，继续上滚可增益至 200%
fn compute_next_volume(current: f64, delta: f64) -> f64 {
    let raw = current + delta;
    let snapped = if delta > 0.0 && current < 100.0 && raw > 100.0 {
        100.0
    } else if delta < 0.0 && current > 100.0 && raw < 100.0 {
        100.0
    } else {
        raw
    };
    snapped.round().clamp(0.0, MAX_VOLUME_PCT)
}

/// 跨线程共享音量调节（支持隐藏 OSD 状态下通过 Host 滚轮/方向键调节并给出顶部轻提示）
pub fn adjust_volume_shared(
    shared: &Arc<Mutex<PlayerSharedState>>,
    mpv: &Arc<MpvPlayer>,
    delta: f64,
) {
    let (next, vol_changed, unmute) = if let Ok(mut st) = shared.lock() {
        let prev = st.volume;
        let next = compute_next_volume(prev, delta);
        let should_unmute = delta > 0.0 && next > 0.5 && st.muted;
        st.volume = next;
        if should_unmute {
            st.muted = false;
        }
        if next < 0.5 || st.muted {
            st.set_toast("静音");
        } else {
            st.set_toast(format!("音量 {}%", next as i32));
        }
        st.touch_activity();
        (next, (next - prev).abs() >= 0.5, should_unmute)
    } else {
        return;
    };
    if unmute && let Err(e) = mpv.set_mute(false) {
        warn!("自动取消静音失败: {e}");
    }
    if vol_changed && let Err(e) = mpv.set_volume(next) {
        warn!("调节音量失败: {e}");
    }
}

/// 跨线程共享静音切换（支持隐藏 OSD 状态下通过快捷键切换静音）
pub fn toggle_mute_shared(shared: &Arc<Mutex<PlayerSharedState>>, mpv: &Arc<MpvPlayer>) {
    let (target_mute, restore_vol) = if let Ok(mut st) = shared.lock() {
        let (nm, rv) = if st.muted || st.volume < 1.0 {
            let rv = if st.volume < 1.0 {
                st.volume = 50.0;
                Some(50.0)
            } else {
                None
            };
            st.muted = false;
            let vol_pct = st.volume.round() as i32;
            st.set_toast(format!("音量 {vol_pct}%"));
            (false, rv)
        } else {
            st.muted = true;
            st.set_toast("已静音");
            (true, None)
        };
        st.touch_activity();
        (nm, rv)
    } else {
        return;
    };
    if let Some(v) = restore_vol
        && let Err(e) = mpv.set_volume(v)
    {
        warn!("恢复音量失败: {e}");
    }
    if let Err(e) = mpv.set_mute(target_mute) {
        warn!("切换静音失败: {e}");
    }
}

/// 一键无损截图并保存至便携数据目录 `data\screenshots\`
pub fn take_screenshot_now(shared: &Arc<Mutex<PlayerSharedState>>, mpv: &Arc<MpvPlayer>) {
    let dir = beaver_core::screenshots_dir();
    let filename = format!(
        "Beaver_{}.png",
        chrono::Local::now().format("%Y%m%d_%H%M%S")
    );
    let path = dir.join(&filename);
    match mpv.take_screenshot(&path, true) {
        Ok(()) => {
            if let Ok(mut st) = shared.lock() {
                st.set_toast(format!("已保存截图: {filename}"));
                st.touch_activity();
            }
        }
        Err(e) => {
            warn!("截图失败: {e}");
            if let Ok(mut st) = shared.lock() {
                st.set_toast(format!("截图失败: {e}"));
                st.touch_activity();
            }
        }
    }
}

/// 跳过当前所处的片头或片尾区间
pub fn skip_active_segment(
    shared: &Arc<Mutex<PlayerSharedState>>,
    mpv: &Arc<MpvPlayer>,
    host: &HostWindowHandle,
    shader_dir: Option<&PathBuf>,
) {
    let seg_opt = shared
        .lock()
        .ok()
        .and_then(|st| st.active_skip_segment(st.position_sec));
    let Some(seg) = seg_opt else {
        return;
    };
    apply_control_command(
        PlayerControlCommand::SeekAbsolute(seg.end_sec),
        shared,
        mpv,
        host,
        shader_dir,
    );
    if let Ok(mut st) = shared.lock() {
        let msg = match seg.kind {
            SkipSegmentKind::Intro => "已跳过片头",
            SkipSegmentKind::Outro => "已跳过片尾",
        };
        st.set_toast(msg);
    }
}

/// 统一执行控制命令（来自 IPC / Host 按键 / OSD 按钮）
pub fn apply_control_command(
    cmd: PlayerControlCommand,
    shared: &Arc<Mutex<PlayerSharedState>>,
    mpv: &Arc<MpvPlayer>,
    host: &HostWindowHandle,
    shader_dir: Option<&PathBuf>,
) {
    match cmd {
        PlayerControlCommand::TogglePause => {
            if let Err(e) = mpv.toggle_pause() {
                warn!("切换暂停失败: {e}");
            }
            if let Ok(mut st) = shared.lock() {
                st.touch_activity();
                st.bump_rev();
            }
        }
        PlayerControlCommand::SetPaused(p) => {
            if let Err(e) = mpv.set_paused(p) {
                warn!("设置暂停状态失败: {e}");
            }
            if let Ok(mut st) = shared.lock() {
                st.paused = p;
                st.touch_activity();
                st.bump_rev();
            }
        }
        PlayerControlCommand::SeekRelative(delta) => {
            if let Err(e) = mpv.seek_relative(delta) {
                warn!("相对跳转失败: {e}");
            }
            if let Ok(mut st) = shared.lock() {
                if st.duration_sec > 0.1 {
                    st.position_sec = (st.position_sec + delta).clamp(0.0, st.duration_sec);
                }
                st.touch_activity();
                st.bump_rev();
            }
        }
        PlayerControlCommand::SeekAbsolute(pos) => {
            let target = pos.max(0.0);
            if let Err(e) = mpv.seek_absolute(target) {
                warn!("绝对跳转失败: {e}");
            }
            if let Ok(mut st) = shared.lock() {
                st.position_sec = if st.duration_sec > 0.1 {
                    target.min(st.duration_sec)
                } else {
                    target
                };
                st.touch_activity();
                st.bump_rev();
            }
        }
        PlayerControlCommand::SetSpeed(spd) => {
            if let Err(e) = mpv.set_speed(spd) {
                warn!("设置倍速失败: {e}");
            }
            if let Ok(mut st) = shared.lock() {
                st.speed = spd;
                st.touch_activity();
                st.bump_rev();
            }
        }
        PlayerControlCommand::SetAnime4k(preset) => {
            let paths = if let Some(dir) = shader_dir {
                preset.resolve_shader_paths(dir)
            } else {
                Vec::new()
            };
            let count = paths.len();
            if let Err(e) = mpv.set_shaders(&paths) {
                warn!("切换 Anime4K 着色器失败: {e}");
                if let Ok(mut st) = shared.lock() {
                    st.last_error = Some(format!("着色器切换失败: {e}"));
                    st.touch_activity();
                    st.bump_rev();
                }
            } else if let Ok(mut st) = shared.lock() {
                st.anime4k_preset = preset;
                st.active_shader_count = count;
                st.last_error = None;
                st.set_toast(format!("Anime4K: {}", preset.display_name()));
                st.touch_activity();
            }
        }
        PlayerControlCommand::ToggleOsd => {
            if let Ok(mut st) = shared.lock() {
                let next = !st.osd_visible;
                st.set_osd_visible(next);
            }
        }
        PlayerControlCommand::ToggleFullscreen => {
            host.toggle_fullscreen();
            if let Ok(mut st) = shared.lock() {
                st.touch_activity();
                st.bump_rev();
            }
        }
        PlayerControlCommand::Shutdown => {
            if let Ok(mut st) = shared.lock() {
                st.should_quit = true;
                let pos = st.position_sec;
                if let Some(tx) = &st.ipc_event_tx {
                    let _ = tx.send(PlayerToApp::PlaybackStopped {
                        final_position_sec: pos,
                        reason: "user_close".to_string(),
                    });
                }
                st.bump_rev();
            }
            // 先隐藏视觉窗口，保留 host_hwnd 直到 mpv.shutdown() 完成 D3D11 资源释放后由 drop(host_win) 销毁
            host.hide();
        }
    }
}

/// 透明 Overlay GPUI 视图：Google TV 影院级无边框沉浸式界面、自动隐藏顶/底栏与上一集/下一集切集
pub struct OverlayView {
    shared: Arc<Mutex<PlayerSharedState>>,
    mpv: Arc<MpvPlayer>,
    host: HostWindowHandle,
    shader_dir: Option<PathBuf>,
    focus_handle: FocusHandle,
    /// 性能诊断胶囊默认关闭，保证纯享画面零干扰
    show_stats_hud: bool,
    active_popover: Option<PlayerPopover>,
    settings_page: PlayerSettingsPage,
    popover_closed_at: Option<(PlayerPopover, Instant)>,
    /// 音量滑动条拖拽状态、临时显示值及滑轨窗口坐标 `(origin_x, width)`
    vol_dragging: bool,
    vol_drag_value: Option<f64>,
    vol_track_bounds: Rc<RefCell<Option<(f32, f32)>>>,
    /// 滚轮/快捷键调音量后在音量条右侧临时展示百分比的截止时刻
    vol_scroll_hint_until: Option<Instant>,
    /// 触控板/平滑滚轮像素级累积量
    vol_wheel_px_accum: f32,
    vol_wheel_last_px_at: Instant,
    last_scale_factor: f32,
    /// 当前弹出抽屉的窗口矩形（用于捕获阶段判断滚轮是否应放行给抽屉内部滚动）
    popover_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    /// 字幕设置面板 5 条滑块拖拽状态与坐标缓存
    sub_slider_dragging: Option<SubSliderKind>,
    sub_slider_bounds: [Rc<RefCell<Option<(f32, f32)>>>; 5],
    /// 字幕设置面板下拉菜单（字体 / ASS 覆盖模式）与缓存字体列表
    sub_open_dropdown: Option<SubDropdownKind>,
    installed_fonts: Option<Vec<String>>,
    /// 顶栏或画面拖拽移动无边框宿主窗口：`(start_cursor_x, start_cursor_y, start_win_x, start_win_y)`
    window_drag: Option<(i32, i32, i32, i32)>,
    /// 右下角拖拽调整无边框宿主窗口：`(start_cursor_x, start_cursor_y, start_win_w, start_win_h)`
    window_resize: Option<(i32, i32, i32, i32)>,
    /// 视频空白区按压记录：`(start_cursor_x, start_cursor_y, start_win_x, start_win_y, click_count)`
    canvas_press: Option<(i32, i32, i32, i32, usize)>,
    last_applied_pos: Option<(i32, i32)>,
    last_applied_size: Option<(i32, i32)>,
    last_screen_cursor: Option<(i32, i32)>,
    /// 长按 `→` 触发 2.5x 倍速快进时保存的原始倍速
    boost_saved_speed: Option<f64>,
    /// 进度条悬停位置比例 `[0.0, 1.0]`
    scrub_hover_ratio: Option<f32>,
    /// 进度条按住拖动状态与实时比例
    scrub_dragging: bool,
    scrub_drag_ratio: Option<f32>,
    last_bar_w: f32,
    /// 从 `data\mpv\input.conf` 加载的自定义快捷键表
    custom_keybinds: HashMap<String, String>,
    /// 快捷抽屉临界阻尼弹簧平滑滚动状态
    popover_scroll_handle: ScrollHandle,
    popover_scroll_pos: f32,
    popover_scroll_target: f32,
    popover_scroll_vel: f32,
    popover_scroll_active: bool,
    popover_scroll_last_tick: Instant,
    /// 防止退出分支重复触发 `detach_overlay_from_host` / `remove_window`
    quit_initiated: bool,
    _watcher: Task<()>,
}

impl OverlayView {
    pub fn new(
        shared: Arc<Mutex<PlayerSharedState>>,
        mpv: Arc<MpvPlayer>,
        host: HostWindowHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let watch_shared = Arc::clone(&shared);
        let watch_host_hwnd = host.hwnd();
        let initial_rev = watch_shared.lock().map(|st| st.state_rev).unwrap_or(0);

        // 自适应高频追踪循环（绕开 .occlude() 与 libmpv 子窗口消息拦截）：
        // 1) 拖拽/缩放/画布按压态 8ms (~125Hz) 实时跟随物理鼠标；
        // 2) 常规态 40ms 轮询 WindowFromPoint 跨子窗口鼠标移动保活与唤醒、3s 自动隐藏及 state_rev 刷新。
        // 重要：所有 Win32 查询（尤其是可能触发 WM_NCHITTEST 的 WindowFromPoint）必须在 this.update(cx, ...) 之外完成，
        // 彻底避免 GPUI App RefCell 同线程重入报错。
        let _watcher = cx.spawn(async move |this, cx| {
            let mut last_rev = initial_rev;
            let mut fast_poll = false;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(if fast_poll { 8 } else { 40 }))
                    .await;

                let (cur_rev, quit, overlay_hwnd) = match watch_shared.lock() {
                    Ok(st) => (st.state_rev, st.should_quit, st.overlay_hwnd),
                    Err(_) => break,
                };
                let left_down = is_left_mouse_down();
                let cursor_over = is_cursor_over_window_tree(watch_host_hwnd, overlay_hwnd);
                let screen_cursor = cursor_pos_screen();
                let overlay_client_rect = if overlay_hwnd != 0 {
                    client_rect_in_screen(overlay_hwnd)
                } else {
                    None
                };

                let res = this.update(cx, |this, cx| {
                    let mut should_notify = cur_rev != last_rev || quit;
                    last_rev = cur_rev;

                    // A1. 顶栏或已升级的窗口拖拽（125Hz 跟随）
                    if let Some((sx, sy, wx, wy)) = this.window_drag {
                        if left_down {
                            if let Some((cx_px, cy_px)) = cursor_pos_screen() {
                                let nx = wx + (cx_px - sx);
                                let ny = wy + (cy_px - sy);
                                if this.last_applied_pos != Some((nx, ny)) {
                                    this.last_applied_pos = Some((nx, ny));
                                    this.host.move_to(nx, ny);
                                }
                                this.touch_activity();
                            }
                        } else {
                            this.window_drag = None;
                            this.last_applied_pos = None;
                            this.touch_activity();
                        }
                    }

                    // A2. 右下角缩放拖拽
                    if let Some((sx, sy, sw, sh)) = this.window_resize {
                        if left_down {
                            if let Some((cx_px, cy_px)) = cursor_pos_screen() {
                                let nw = (sw + (cx_px - sx)).max(640);
                                let nh = (sh + (cy_px - sy)).max(360);
                                if this.last_applied_size != Some((nw, nh)) {
                                    this.last_applied_size = Some((nw, nh));
                                    this.host.resize_to(nw, nh);
                                }
                                this.touch_activity();
                            }
                        } else {
                            this.window_resize = None;
                            this.last_applied_size = None;
                            this.touch_activity();
                        }
                    }

                    // A2.5 音量条或进度条拖出窗口边缘时用物理鼠标兜底跟随，松开左键释放拖拽状态
                    if this.vol_dragging {
                        if left_down {
                            if let (Some((cx_px, _)), Some(rect)) =
                                (screen_cursor, overlay_client_rect)
                            {
                                let win_x = (cx_px - rect.x) as f32 / this.last_scale_factor.max(0.5);
                                if this.update_volume_from_window_x(win_x) {
                                    should_notify = true;
                                }
                            }
                        } else {
                            this.vol_dragging = false;
                            this.vol_drag_value = None;
                            should_notify = true;
                        }
                    }
                    if let Some(until) = this.vol_scroll_hint_until
                        && Instant::now() >= until
                    {
                        this.vol_scroll_hint_until = None;
                        should_notify = true;
                    }
                    if this.scrub_dragging && !left_down {
                        this.scrub_dragging = false;
                        if let Some(r) = this.scrub_drag_ratio.take() {
                            let dur = this.shared.lock().map(|st| st.duration_sec).unwrap_or(0.0);
                            if dur > 0.1 {
                                this.run_cmd(PlayerControlCommand::SeekAbsolute(r as f64 * dur));
                            }
                        }
                        should_notify = true;
                    }
                    // A2.6 字幕滑块拖出窗口边缘兜底跟随，松手回传主程序持久化
                    if let Some(kind) = this.sub_slider_dragging {
                        if left_down {
                            if let (Some((cx_px, _)), Some(rect)) =
                                (screen_cursor, overlay_client_rect)
                            {
                                let win_x =
                                    (cx_px - rect.x) as f32 / this.last_scale_factor.max(0.5);
                                if this.update_sub_slider_from_window_x(kind, win_x) {
                                    should_notify = true;
                                }
                            }
                        } else {
                            this.sub_slider_dragging = None;
                            this.commit_subtitle_settings();
                            should_notify = true;
                        }
                    }

                    // A3. 视频空白区按压：移动 >= 6px 升级为窗口拖动；直接松手则判为单击暂停或双击全屏
                    if let Some((sx, sy, wx, wy, click_count)) = this.canvas_press {
                        if left_down {
                            if !this.host.is_fullscreen()
                                && !this.host.is_maximized()
                                && let Some((cx_px, cy_px)) = cursor_pos_screen()
                                && (cx_px - sx).abs() + (cy_px - sy).abs() >= DRAG_THRESHOLD_PX
                            {
                                this.canvas_press = None;
                                this.window_drag = Some((sx, sy, wx, wy));
                                let nx = wx + (cx_px - sx);
                                let ny = wy + (cy_px - sy);
                                this.last_applied_pos = Some((nx, ny));
                                this.host.move_to(nx, ny);
                                this.touch_activity();
                            }
                        } else {
                            this.canvas_press = None;
                            this.touch_activity();
                            let closed_just_now = this
                                .popover_closed_at
                                .is_some_and(|(_, ts)| ts.elapsed() < Duration::from_millis(350));
                            let click_pause = this
                                .shared
                                .lock()
                                .map(|st| st.click_canvas_pause)
                                .unwrap_or(true);
                            if this.active_popover.is_some() || closed_just_now {
                                this.active_popover = None;
                                this.settings_page = PlayerSettingsPage::Root;
                                this.popover_closed_at = None;
                            } else if click_count >= 2 {
                                this.run_cmd(PlayerControlCommand::ToggleFullscreen);
                            } else if click_pause {
                                this.run_cmd(PlayerControlCommand::TogglePause);
                            }
                            should_notify = true;
                        }
                    }

                    // B. 跨 libmpv 子窗口与 .occlude() 的无盲区鼠标移动保活与唤醒（cursor_over 已在 update 外查询）
                    if let Some((cx_px, cy_px)) = cursor_over {
                        let prev = this.last_screen_cursor;
                        let moved_small = prev
                            .map(|(px, py)| (cx_px - px).abs() + (cy_px - py).abs() >= 3)
                            .unwrap_or(false);
                        this.last_screen_cursor = Some((cx_px, cy_px));

                        if let Ok(mut st) = this.shared.lock() {
                            if st.osd_visible {
                                if moved_small {
                                    st.touch_activity();
                                }
                            } else {
                                let cooled_down = st
                                    .osd_hidden_at
                                    .map(|t| t.elapsed() >= WAKE_COOLDOWN)
                                    .unwrap_or(true);
                                if st.can_wake_on_mouse_move() || (cooled_down && left_down) {
                                    st.set_osd_visible(true);
                                    last_rev = st.state_rev;
                                    should_notify = true;
                                }
                            }
                        }
                    } else {
                        this.last_screen_cursor = None;
                    }

                    // C. 播放中无操作满设置秒数（0 = 永不隐藏）且无弹窗/拖拽时自动隐藏顶栏与底栏
                    let is_busy = this.active_popover.is_some()
                        || this.window_drag.is_some()
                        || this.window_resize.is_some()
                        || this.canvas_press.is_some()
                        || this.vol_dragging
                        || this.scrub_dragging
                        || this.sub_slider_dragging.is_some()
                        || this.boost_saved_speed.is_some();
                    if let Ok(mut st) = this.shared.lock() {
                        if let Some((_, ts)) = &st.toast
                            && ts.elapsed() >= TOAST_DURATION
                        {
                            st.toast = None;
                            st.bump_rev();
                            last_rev = st.state_rev;
                            should_notify = true;
                        }
                        if !is_busy
                            && st.osd_auto_hide_sec > 0
                            && st.osd_visible
                            && !st.paused
                            && st.last_activity_at.elapsed()
                                >= Duration::from_secs(st.osd_auto_hide_sec as u64)
                        {
                            st.set_osd_visible(false);
                            last_rev = st.state_rev;
                            should_notify = true;
                        }
                    }

                    fast_poll = this.window_drag.is_some()
                        || this.window_resize.is_some()
                        || this.canvas_press.is_some()
                        || this.vol_dragging
                        || this.scrub_dragging
                        || this.sub_slider_dragging.is_some();

                    if should_notify {
                        cx.notify();
                    }
                });

                if res.is_err() || quit {
                    break;
                }
            }
        });

        let custom_keybinds = {
            let path = shared.lock().ok().and_then(|st| st.input_conf_path.clone());
            load_custom_keybinds(path.as_ref())
        };
        Self {
            shared,
            mpv,
            host,
            shader_dir: find_shader_dir(),
            focus_handle,
            show_stats_hud: false,
            active_popover: None,
            settings_page: PlayerSettingsPage::Root,
            popover_closed_at: None,
            vol_dragging: false,
            vol_drag_value: None,
            vol_track_bounds: Rc::new(RefCell::new(None)),
            vol_scroll_hint_until: None,
            vol_wheel_px_accum: 0.0,
            vol_wheel_last_px_at: Instant::now(),
            last_scale_factor: 1.0,
            popover_bounds: Rc::new(RefCell::new(None)),
            sub_slider_dragging: None,
            sub_slider_bounds: std::array::from_fn(|_| Rc::new(RefCell::new(None))),
            sub_open_dropdown: None,
            installed_fonts: None,
            window_drag: None,
            window_resize: None,
            canvas_press: None,
            last_applied_pos: None,
            last_applied_size: None,
            last_screen_cursor: None,
            boost_saved_speed: None,
            scrub_hover_ratio: None,
            scrub_dragging: false,
            scrub_drag_ratio: None,
            last_bar_w: 1.0,
            custom_keybinds,
            popover_scroll_handle: ScrollHandle::new(),
            popover_scroll_pos: 0.0,
            popover_scroll_target: 0.0,
            popover_scroll_vel: 0.0,
            popover_scroll_active: false,
            popover_scroll_last_tick: Instant::now(),
            quit_initiated: false,
            _watcher,
        }
    }

    fn format_time(sec: f64) -> String {
        let total = sec.max(0.0) as u64;
        let h = total / 3600;
        let m = (total % 3600) / 60;
        let s = total % 60;
        if h > 0 {
            format!("{h:02}:{m:02}:{s:02}")
        } else {
            format!("{m:02}:{s:02}")
        }
    }

    fn format_speed(spd: f64) -> String {
        if (spd - spd.round()).abs() < 0.01 {
            format!("{:.1}x", spd)
        } else if (spd * 10.0 - (spd * 10.0).round()).abs() < 0.01 {
            format!("{:.1}x", spd)
        } else {
            format!("{:.2}x", spd)
        }
    }

    fn touch_activity(&self) {
        if let Ok(mut st) = self.shared.lock() {
            st.touch_activity();
        }
    }

    fn adjust_volume(&mut self, delta: f64) {
        adjust_volume_shared(&self.shared, &self.mpv, delta);
        self.vol_scroll_hint_until = Some(Instant::now() + Duration::from_secs(2));
    }

    fn toggle_mute(&self) {
        toggle_mute_shared(&self.shared, &self.mpv);
    }

    fn update_volume_from_window_x(&mut self, win_x: f32) -> bool {
        let bounds = *self.vol_track_bounds.borrow();
        let Some((left, width)) = bounds else {
            return false;
        };
        if width <= 1.0 {
            return false;
        }
        let ratio = ((win_x - left) / width).clamp(0.0, 1.0) as f64;
        let next = (ratio * 100.0).round();
        let drag_changed = self
            .vol_drag_value
            .map(|v| (v - next).abs() >= 0.5)
            .unwrap_or(true);
        self.vol_drag_value = Some(next);
        let (vol_changed, unmute) = if let Ok(mut st) = self.shared.lock() {
            let changed = (st.volume - next).abs() >= 0.5;
            st.volume = next;
            let should_unmute = next > 0.5 && st.muted;
            if should_unmute {
                st.muted = false;
            }
            st.touch_activity();
            if changed || should_unmute {
                st.bump_rev();
            }
            (changed, should_unmute)
        } else {
            return drag_changed;
        };
        if unmute && let Err(e) = self.mpv.set_mute(false) {
            warn!("自动取消静音失败: {e}");
        }
        if vol_changed && let Err(e) = self.mpv.set_volume(next) {
            warn!("拖动调节音量失败: {e}");
        }
        drag_changed || vol_changed || unmute
    }

    fn run_cmd(&self, cmd: PlayerControlCommand) {
        apply_control_command(
            cmd,
            &self.shared,
            &self.mpv,
            &self.host,
            self.shader_dir.as_ref(),
        );
    }

    fn toggle_stats_overlay(&mut self) {
        match self.mpv.toggle_stats_overlay() {
            Ok(()) => {
                self.show_stats_hud = !self.show_stats_hud;
                self.touch_activity();
            }
            Err(e) => {
                warn!("切换统计信息浮层失败: {e}");
            }
        }
    }

    fn reset_popover_scroll(&mut self) {
        self.popover_scroll_active = false;
        self.popover_scroll_pos = 0.0;
        self.popover_scroll_target = 0.0;
        self.popover_scroll_vel = 0.0;
        self.popover_scroll_handle
            .set_offset(point(px(0.), px(0.)));
    }

    fn commit_subtitle_settings(&self) {
        if let Ok(st) = self.shared.lock() {
            st.notify_subtitle_settings_changed();
        }
    }

    fn update_sub_slider_from_window_x(&mut self, kind: SubSliderKind, win_x: f32) -> bool {
        let Some((left, width)) = *self.sub_slider_bounds[kind.index()].borrow() else {
            return false;
        };
        if width <= 1.0 {
            return false;
        }
        let ratio = ((win_x - left) / width).clamp(0.0, 1.0);
        let (min_v, max_v, step) = kind.bounds();
        let raw = min_v + (max_v - min_v) * ratio;
        let snapped = ((raw / step).round() * step).clamp(min_v, max_v).round() as u32;

        let changed = if let Ok(mut st) = self.shared.lock() {
            let preset = st.active_subtitle_preset_mut();
            let c = match kind {
                SubSliderKind::FontSize => {
                    let old = preset.font_size;
                    preset.font_size = snapped;
                    old != snapped
                }
                SubSliderKind::Pos => {
                    let old = preset.pos;
                    preset.pos = snapped;
                    old != snapped
                }
                SubSliderKind::BorderSize => {
                    let old = preset.border_size;
                    preset.border_size = snapped;
                    old != snapped
                }
                SubSliderKind::ShadowOffset => {
                    let old = preset.shadow_offset;
                    preset.shadow_offset = snapped;
                    old != snapped
                }
                SubSliderKind::ScalePct => {
                    let old = preset.scale_pct;
                    preset.scale_pct = snapped;
                    let changed = old != snapped;
                    if changed {
                        st.sub_scale = (snapped as f64) / 100.0;
                    }
                    changed
                }
            };
            st.touch_activity();
            if c {
                st.bump_rev();
            }
            c
        } else {
            return false;
        };

        if changed {
            match kind {
                SubSliderKind::FontSize => {
                    let _ = self.mpv.set_sub_font_size(snapped);
                }
                SubSliderKind::Pos => {
                    let _ = self.mpv.set_sub_pos(snapped);
                }
                SubSliderKind::BorderSize => {
                    let _ = self.mpv.set_sub_border_size(snapped);
                }
                SubSliderKind::ShadowOffset => {
                    let _ = self.mpv.set_sub_shadow_offset(snapped);
                }
                SubSliderKind::ScalePct => {
                    let _ = self.mpv.set_sub_scale((snapped as f64) / 100.0);
                }
            }
        }
        changed
    }

    fn toggle_popover(&mut self, target: PlayerPopover, cx: &mut Context<Self>) {
        let just_closed_same = matches!(
            self.popover_closed_at,
            Some((p, ts)) if p == target && ts.elapsed() < Duration::from_millis(80)
        );
        self.sub_open_dropdown = None;
        self.sub_slider_dragging = None;
        if self.active_popover == Some(target) || just_closed_same {
            self.active_popover = None;
            self.settings_page = PlayerSettingsPage::Root;
            self.popover_closed_at = None;
        } else {
            self.active_popover = Some(target);
            if target == PlayerPopover::Settings {
                self.settings_page = PlayerSettingsPage::Root;
            }
            self.popover_closed_at = None;
            self.reset_popover_scroll();
        }
        self.touch_activity();
        cx.notify();
    }

    fn add_popover_scroll_delta(&mut self, delta_px: f32) {
        let cur_y = f32::from(self.popover_scroll_handle.offset().y);
        let max_y = f32::from(self.popover_scroll_handle.max_offset().y).max(0.0);
        if max_y <= 0.5 {
            return;
        }
        if !self.popover_scroll_active {
            self.popover_scroll_pos = cur_y;
            self.popover_scroll_target = cur_y;
            self.popover_scroll_vel = 0.0;
            self.popover_scroll_last_tick = Instant::now();
        }
        self.popover_scroll_target = (self.popover_scroll_target + delta_px).clamp(-max_y, 0.0);
        self.popover_scroll_active = true;
    }

    fn tick_popover_scroll(&mut self, now: Instant) -> bool {
        if !self.popover_scroll_active {
            return false;
        }
        let max_y = f32::from(self.popover_scroll_handle.max_offset().y).max(0.0);
        let dt = now
            .saturating_duration_since(self.popover_scroll_last_tick)
            .as_secs_f32()
            .clamp(0.001, 0.05);
        self.popover_scroll_last_tick = now;

        let target = self.popover_scroll_target.clamp(-max_y, 0.0);
        self.popover_scroll_target = target;
        let omega = 13.0_f32;
        let x0 = self.popover_scroll_pos - target;
        let e = (-omega * dt).exp();
        let c2 = self.popover_scroll_vel + omega * x0;
        let new_pos = target + (x0 + c2 * dt) * e;
        let new_vel = (self.popover_scroll_vel - omega * c2 * dt) * e;

        if (new_pos - target).abs() < 0.35 && new_vel.abs() < 4.0 {
            self.popover_scroll_pos = target;
            self.popover_scroll_vel = 0.0;
            self.popover_scroll_active = false;
            self.popover_scroll_handle
                .set_offset(point(px(0.), px(target)));
            return false;
        }

        self.popover_scroll_pos = new_pos.clamp(-max_y, 0.0);
        self.popover_scroll_vel = new_vel;
        self.popover_scroll_handle
            .set_offset(point(px(0.), px(self.popover_scroll_pos)));
        true
    }
}

impl Render for OverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (
            title,
            pos,
            dur,
            paused,
            speed,
            volume,
            muted,
            buffering,
            loading_media,
            spin_phase,
            fullscreen,
            maximized,
            pip,
            osd_visible,
            hdr_mode,
            playback_quality,
            is_transcoding,
            anime4k,
            scale_mode,
            skip_mode,
            danmaku_snapshot,
            danmaku_count,
            danmaku_enabled,
            danmaku_opacity_pct,
            danmaku_area_label,
            danmaku_area_fraction,
            danmaku_offset_sec,
            danmaku_source_name,
            danmaku_pool_count,
            danmaku_filter_cfg,
            danmaku_heatmap,
            has_prev_episode,
            has_next_episode,
            episode_hint,
            episodes,
            current_episode_index,
            tracks,
            routes,
            trickplay_info,
            show_trickplay,
            show_chapters,
            trickplay_thumbs,
            online_subtitles,
            online_sub_loading,
            online_sub_error,
            active_skip,
            cache_time_sec,
            cache_speed_bps,
            chapters,
            sub_delay_sec,
            subtitle_active_preset,
            active_subtitle_style,
            toast_msg,
            should_quit,
            last_error,
        ) = {
            let mut st = self.shared.lock().unwrap();
            let paused = st.paused;
            let speed = st.speed;
            let cur_pos = st.position_sec;
            st.danmaku.tick(paused, speed, cur_pos);
            // 剧集尾声（>=85% 或剩余 <=120s）触发下一集智能预加载
            if st.preload_next_episode
                && st.has_next_episode
                && !st.preload_requested_for_session
                && st.duration_sec > 30.0
                && (cur_pos / st.duration_sec >= 0.85 || st.duration_sec - cur_pos <= 120.0)
            {
                st.preload_requested_for_session = true;
                if let Some(tx) = &st.ipc_event_tx {
                    let _ = tx.send(PlayerToApp::RequestPreloadNext);
                }
            }
            let active_skip = st.active_skip_segment(cur_pos);
            let toast_msg = st.toast.as_ref().map(|(m, _)| m.clone());
            let spin_phase = Instant::now()
                .duration_since(st.spin_started_at)
                .as_secs_f32()
                * std::f32::consts::TAU
                / 0.85;
            (
                st.title.clone(),
                st.position_sec,
                st.duration_sec,
                st.paused,
                st.speed,
                st.volume,
                st.muted,
                st.buffering,
                st.loading_media,
                spin_phase,
                st.fullscreen,
                st.maximized,
                st.pip,
                st.osd_visible,
                st.hdr_mode,
                st.playback_quality,
                st.is_transcoding,
                st.anime4k_preset,
                st.scale_mode,
                st.skip_mode,
                st.danmaku.items.clone(),
                st.danmaku.active_count(),
                st.danmaku.enabled,
                st.danmaku.opacity_pct,
                st.danmaku.area_label(),
                st.danmaku.area_fraction,
                st.danmaku.offset_sec,
                st.danmaku.source_name.clone(),
                st.danmaku.pool_count(),
                st.danmaku.filter_config.clone(),
                st.danmaku.heatmap.clone(),
                st.has_prev_episode,
                st.has_next_episode,
                st.episode_hint.clone(),
                st.episodes.clone(),
                st.current_episode_index,
                st.tracks.clone(),
                st.routes.clone(),
                st.trickplay.clone(),
                st.show_trickplay,
                st.show_chapters,
                st.trickplay_thumbs.clone(),
                st.online_subtitles.clone(),
                st.online_sub_loading,
                st.online_sub_error.clone(),
                active_skip,
                st.cache_time_sec,
                st.cache_speed_bps,
                st.chapters.clone(),
                st.sub_delay_sec,
                st.subtitle_active_preset.min(1),
                st.active_subtitle_preset().clone(),
                toast_msg,
                st.should_quit,
                st.last_error.clone(),
            )
        };

        if should_quit {
            if !self.quit_initiated {
                self.quit_initiated = true;
                let overlay_hwnd = self.shared.lock().map(|st| st.overlay_hwnd).unwrap_or(0);
                detach_overlay_from_host(overlay_hwnd);
                self.host.register_overlay_hwnd(0);
                window.remove_window();
                cx.quit();
            }
            return div().id("player-overlay-closing").size_full();
        }

        let pop_scrolling = self.tick_popover_scroll(Instant::now());

        // 仅在 Render::render 内按需请求下一帧，驱动播放、弹幕、加载圆环或抽屉平滑滚动渲染
        if !paused || danmaku_count > 0 || pop_scrolling || loading_media || buffering {
            window.request_animation_frame();
        }

        self.last_scale_factor = window.scale_factor();
        if self.active_popover.is_none() {
            *self.popover_bounds.borrow_mut() = None;
        }
        let viewport = window.viewport_size();
        let vw = f32::from(viewport.width).max(1.0);
        let vh = f32::from(viewport.height).max(1.0);
        let bar_w = (vw - SCRUB_PAD_X * 2.0).max(1.0);
        self.last_bar_w = bar_w;
        let display_pos = if self.scrub_dragging
            && let Some(r) = self.scrub_drag_ratio
            && dur > 0.1
        {
            r as f64 * dur
        } else {
            pos
        };
        let progress_ratio = if self.scrub_dragging && let Some(r) = self.scrub_drag_ratio {
            r.clamp(0.0, 1.0)
        } else if dur > 0.1 {
            (pos / dur).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let cache_ratio = if dur > 0.1 {
            (cache_time_sec / dur).clamp(progress_ratio as f64, 1.0) as f32
        } else {
            progress_ratio
        };
        let fill_px = bar_w * progress_ratio;
        let cache_px = bar_w * cache_ratio;
        let track_h = if self.scrub_hover_ratio.is_some() || self.scrub_dragging {
            6.0_f32
        } else {
            4.0_f32
        };
        let knob_top = -(14.0 - track_h) * 0.5;
        let knob_x = (fill_px - 7.0).clamp(0.0, (bar_w - 14.0).max(0.0));

        // 根容器保持完全透明，直接透出底层 libmpv HDR 视频画面，并处理键盘快捷键
        let mut root = div()
            .id("player-overlay-root")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgba(0x0000_0000))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                this.touch_activity();
                let key = ev.keystroke.key.as_str();
                if !this.custom_keybinds.is_empty() {
                    let mut combo = String::new();
                    if ev.keystroke.modifiers.control {
                        combo.push_str("ctrl+");
                    }
                    if ev.keystroke.modifiers.alt {
                        combo.push_str("alt+");
                    }
                    if ev.keystroke.modifiers.shift {
                        combo.push_str("shift+");
                    }
                    combo.push_str(&key.to_ascii_lowercase());
                    if let Some(cmd) = this
                        .custom_keybinds
                        .get(&combo)
                        .or_else(|| this.custom_keybinds.get(&key.to_ascii_lowercase()))
                    {
                        if let Err(e) = this.mpv.command_string(cmd) {
                            warn!("执行 input.conf 命令「{cmd}」失败: {e}");
                        }
                        cx.notify();
                        return;
                    }
                }
                match key {
                    "space" => {
                        this.run_cmd(PlayerControlCommand::TogglePause);
                        cx.notify();
                    }
                    "left" => {
                        this.run_cmd(PlayerControlCommand::SeekRelative(-10.0));
                        cx.notify();
                    }
                    "right" => {
                        if ev.is_held {
                            if this.boost_saved_speed.is_none() {
                                let orig = this.shared.lock().map(|st| st.speed).unwrap_or(1.0);
                                this.boost_saved_speed = Some(orig);
                                this.run_cmd(PlayerControlCommand::SetSpeed(2.5));
                            }
                        } else {
                            this.run_cmd(PlayerControlCommand::SeekRelative(10.0));
                        }
                        cx.notify();
                    }
                    "i" => {
                        if ev.keystroke.modifiers.shift {
                            this.toggle_stats_overlay();
                        } else {
                            this.host.toggle_pip();
                        }
                        cx.notify();
                    }
                    "s" => {
                        skip_active_segment(
                            &this.shared,
                            &this.mpv,
                            &this.host,
                            this.shader_dir.as_ref(),
                        );
                        cx.notify();
                    }
                    "f12" => {
                        take_screenshot_now(&this.shared, &this.mpv);
                        cx.notify();
                    }
                    "[" | "pageup" => {
                        if let Ok(mut st) = this.shared.lock() {
                            st.request_episode_delta(-1);
                        }
                        cx.notify();
                    }
                    "]" | "pagedown" => {
                        if let Ok(mut st) = this.shared.lock() {
                            st.request_episode_delta(1);
                        }
                        cx.notify();
                    }
                    "up" => {
                        this.adjust_volume(10.0);
                        cx.notify();
                    }
                    "down" => {
                        this.adjust_volume(-10.0);
                        cx.notify();
                    }
                    "m" => {
                        this.toggle_mute();
                        cx.notify();
                    }
                    "f" => {
                        this.run_cmd(PlayerControlCommand::ToggleFullscreen);
                        cx.notify();
                    }
                    "h" => {
                        this.active_popover = None;
                        this.settings_page = PlayerSettingsPage::Root;
                        this.popover_closed_at = None;
                        this.run_cmd(PlayerControlCommand::ToggleOsd);
                        cx.notify();
                    }
                    "escape" => {
                        if this.active_popover.is_some() {
                            this.active_popover = None;
                            this.settings_page = PlayerSettingsPage::Root;
                            this.popover_closed_at = None;
                            cx.notify();
                        } else if fullscreen {
                            this.run_cmd(PlayerControlCommand::ToggleFullscreen);
                            cx.notify();
                        }
                    }
                    _ => {}
                }
            }))
            .on_key_up(cx.listener(|this, ev: &KeyUpEvent, _, cx| {
                if ev.keystroke.key.as_str() == "right"
                    && let Some(orig) = this.boost_saved_speed.take()
                {
                    this.run_cmd(PlayerControlCommand::SetSpeed(orig));
                    cx.notify();
                }
            }));

        // 捕获阶段全局输入钩子：绕开 bottom_scrim / vol-slider-hit / gtv-scrub-bar 的 .occlude() 阻塞，
        // 保证音量条/进度条跨区域丝滑拖拽，以及全窗口鼠标滚轮无盲区调节音量（0%→100%→200%）
        let cap_view = cx.entity().downgrade();
        let cap_pop_bounds = Rc::clone(&self.popover_bounds);
        let input_capture_hook = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let wv_move = cap_view.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                    if !phase.capture() {
                        return;
                    }
                    let handled = wv_move
                        .update(cx, |this, cx| {
                            if this.vol_dragging {
                                if this.update_volume_from_window_x(f32::from(ev.position.x)) {
                                    cx.notify();
                                }
                                true
                            } else if let Some(kind) = this.sub_slider_dragging {
                                if this.update_sub_slider_from_window_x(
                                    kind,
                                    f32::from(ev.position.x),
                                ) {
                                    cx.notify();
                                }
                                true
                            } else if this.scrub_dragging {
                                let mx = f32::from(ev.position.x);
                                let ratio =
                                    ((mx - SCRUB_PAD_X) / this.last_bar_w.max(1.0)).clamp(0.0, 1.0);
                                this.scrub_drag_ratio = Some(ratio);
                                this.scrub_hover_ratio = Some(ratio);
                                this.touch_activity();
                                cx.notify();
                                true
                            } else {
                                false
                            }
                        })
                        .unwrap_or(false);
                    if handled {
                        cx.stop_propagation();
                    }
                });

                let wv_up = cap_view.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                    if !phase.capture() || ev.button != MouseButton::Left {
                        return;
                    }
                    let handled = wv_up
                        .update(cx, |this, cx| {
                            let mut did_any = false;
                            if this.vol_dragging {
                                this.vol_dragging = false;
                                this.vol_drag_value = None;
                                did_any = true;
                            }
                            if this.sub_slider_dragging.take().is_some() {
                                this.commit_subtitle_settings();
                                did_any = true;
                            }
                            if this.scrub_dragging {
                                this.scrub_dragging = false;
                                if let Some(r) = this.scrub_drag_ratio.take() {
                                    let dur = this
                                        .shared
                                        .lock()
                                        .map(|st| st.duration_sec)
                                        .unwrap_or(0.0);
                                    if dur > 0.1 {
                                        this.run_cmd(PlayerControlCommand::SeekAbsolute(
                                            r as f64 * dur,
                                        ));
                                    }
                                }
                                did_any = true;
                            }
                            if did_any {
                                cx.notify();
                            }
                            did_any
                        })
                        .unwrap_or(false);
                    if handled {
                        cx.stop_propagation();
                    }
                });

                let wv_scroll = cap_view.clone();
                let pop_bounds_ref = Rc::clone(&cap_pop_bounds);
                window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx| {
                    if !phase.capture() {
                        return;
                    }
                    let handled = wv_scroll
                        .update(cx, |this, cx| {
                            if this.active_popover.is_some()
                                && let Some(pb) = *pop_bounds_ref.borrow()
                                && pb.contains(&ev.position)
                            {
                                return false;
                            }
                            match ev.delta {
                                ScrollDelta::Lines(lines) => {
                                    if lines.y.abs() > 0.001 {
                                        let step = if lines.y > 0.0 { 5.0 } else { -5.0 };
                                        this.adjust_volume(step);
                                        cx.notify();
                                        true
                                    } else {
                                        false
                                    }
                                }
                                ScrollDelta::Pixels(_) => {
                                    let dy =
                                        f32::from(ev.delta.pixel_delta(window.line_height()).y);
                                    if dy.abs() <= 0.1 {
                                        return false;
                                    }
                                    if this.vol_wheel_last_px_at.elapsed()
                                        > Duration::from_millis(400)
                                    {
                                        this.vol_wheel_px_accum = 0.0;
                                    }
                                    this.vol_wheel_last_px_at = Instant::now();
                                    this.vol_wheel_px_accum += dy;
                                    let mut stepped = false;
                                    while this.vol_wheel_px_accum.abs() >= 24.0 {
                                        let step = if this.vol_wheel_px_accum > 0.0 {
                                            this.vol_wheel_px_accum -= 24.0;
                                            5.0
                                        } else {
                                            this.vol_wheel_px_accum += 24.0;
                                            -5.0
                                        };
                                        this.adjust_volume(step);
                                        stepped = true;
                                    }
                                    if stepped {
                                        cx.notify();
                                    }
                                    true
                                }
                            }
                        })
                        .unwrap_or(false);
                    if handled {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .size_0();
        root = root.child(input_capture_hook);

        // 1. 高刷三轨弹幕层（滚动 / 顶部固定 / 底部固定，遵循不透明度与显示区域设置）
        if danmaku_enabled {
            let top_margin = 64.0;
            let bottom_safe = 136.0;
            let usable_h = (vh - top_margin - bottom_safe).max(120.0);
            let max_y = top_margin + usable_h * danmaku_area_fraction.clamp(0.25, 1.0);
            let lane_height = 30.0;
            let alpha_u32 = ((danmaku_opacity_pct.clamp(20, 100) as f32 / 100.0) * 255.0) as u32;

            for dm in danmaku_snapshot.iter().take(550) {
                let color = rgba((dm.color_rgb << 8) | alpha_u32);
                match dm.mode {
                    DanmakuMode::Scroll => {
                        let x = vw * (1.0 - dm.progress);
                        if x < -600.0 || x > vw + 120.0 {
                            continue;
                        }
                        let y = top_margin + (dm.lane as f32) * lane_height;
                        if y > max_y {
                            continue;
                        }
                        let el = div()
                            .absolute()
                            .left(px(x))
                            .top(px(y))
                            .whitespace_nowrap()
                            .text_color(color)
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(18.))
                            .child(dm.text.clone());
                        root = root.child(el);
                    }
                    DanmakuMode::Top => {
                        let y = top_margin + (dm.lane as f32) * lane_height;
                        if y > max_y {
                            continue;
                        }
                        root = root.child(
                            div()
                                .absolute()
                                .top(px(y))
                                .left_0()
                                .right_0()
                                .flex()
                                .justify_center()
                                .child(
                                    div()
                                        .whitespace_nowrap()
                                        .text_color(color)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(px(19.))
                                        .child(dm.text.clone()),
                                ),
                        );
                    }
                    DanmakuMode::Bottom => {
                        let y = (vh - bottom_safe - 28.0) - (dm.lane as f32) * lane_height;
                        if y < top_margin {
                            continue;
                        }
                        root = root.child(
                            div()
                                .absolute()
                                .top(px(y))
                                .left_0()
                                .right_0()
                                .flex()
                                .justify_center()
                                .child(
                                    div()
                                        .whitespace_nowrap()
                                        .text_color(color)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(px(19.))
                                        .child(dm.text.clone()),
                                ),
                        );
                    }
                }
            }
        }

        // 2. 空白画布交互层（仅交互模式下挂载：单击播/停或收起弹窗，双击全屏，按住拖动>=6px直接移动窗口）
        if osd_visible {
            root = root.child(
                div()
                    .id("player-canvas-hit")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                            window.focus(&this.focus_handle, cx);
                            this.touch_activity();
                            let closed_just_now = this
                                .popover_closed_at
                                .is_some_and(|(_, ts)| ts.elapsed() < Duration::from_millis(120));
                            if this.active_popover.is_some() || closed_just_now {
                                this.active_popover = None;
                                this.settings_page = PlayerSettingsPage::Root;
                                this.popover_closed_at = None;
                                cx.notify();
                                return;
                            }
                            if let (Some((sx, sy)), Some(rect)) = (
                                cursor_pos_screen(),
                                window_rect_screen(this.host.hwnd()),
                            ) {
                                this.canvas_press =
                                    Some((sx, sy, rect.x, rect.y, ev.click_count));
                            } else if ev.click_count >= 2 {
                                this.run_cmd(PlayerControlCommand::ToggleFullscreen);
                                cx.notify();
                            } else if this
                                .shared
                                .lock()
                                .map(|st| st.click_canvas_pause)
                                .unwrap_or(true)
                            {
                                this.run_cmd(PlayerControlCommand::TogglePause);
                                cx.notify();
                            }
                        }),
                    ),
            );
        }

        // 3. 中央极简旋转圆环加载指示器（直链解析中或缓冲中均仅显示圆环，无文字与外框）
        if loading_media || buffering {
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(player_loading_ring(38.0, 3.2, spin_phase)),
            );
            // 隐藏控制栏后仍处于加载/缓冲时，在右上角保持显示实时缓冲速度
            if !osd_visible && !pip {
                root = root.child(
                    div()
                        .absolute()
                        .top(px(58.))
                        .right(px(32.))
                        .child(osd_shadow_text(format_cache_speed(cache_speed_bps))),
                );
            }
        }

        // 3.5 顶部居中轻提示（长按 2.5x 快进药丸 / 操作 Toast）
        if self.boost_saved_speed.is_some() {
            root = root.child(
                div()
                    .absolute()
                    .top(px(if osd_visible { 72.0 } else { 22.0 }))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px_4()
                            .py_1p5()
                            .rounded_full()
                            .bg(rgba(0x0E0F_12D8))
                            .border_1()
                            .border_color(rgba(0xFFFF_FF28))
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                            .child(IconName::FastForward)
                            .child("2.5x 快进中"),
                    ),
            );
        } else if let Some(msg) = toast_msg {
            root = root.child(
                div()
                    .absolute()
                    .top(px(if osd_visible { 72.0 } else { 22.0 }))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px_4()
                            .py_1p5()
                            .rounded_full()
                            .bg(rgba(0x0E0F_12D8))
                            .border_1()
                            .border_color(rgba(0xFFFF_FF24))
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                            .child(msg),
                    ),
            );
        }

        // 4. 顶部全幅沉浸式暗角栏（无返回按钮、无原生白条；融入窗口拖拽与极简控制胶囊）
        if osd_visible {
            let meta_line = if pip {
                episode_hint.clone().unwrap_or_else(|| "画中画".to_string())
            } else {
                episode_hint.clone().unwrap_or_default()
            };

            let top_scrim = div()
                .id("player-top-scrim")
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(116.))
                .pt(px(16.))
                .px(px(28.))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(rgba(0x0E0F_12DC), 0.0),
                    linear_color_stop(rgba(0x0E0F_1200), 1.0),
                ))
                .flex()
                .items_start()
                .justify_between()
                .gap_3()
                .occlude()
                // 整条顶部沉浸栏（除右侧按钮区外）均可直接按住拖动窗口，双击最大化/还原
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                        window.focus(&this.focus_handle, cx);
                        cx.stop_propagation();
                        this.touch_activity();
                        if ev.click_count == 2 {
                            this.host.toggle_maximize();
                        } else if !fullscreen
                            && !maximized
                            && let (Some((sx, sy)), Some(rect)) = (
                                cursor_pos_screen(),
                                window_rect_screen(this.host.hwnd()),
                            )
                        {
                            this.last_applied_pos = Some((rect.x, rect.y));
                            this.window_drag = Some((sx, sy, rect.x, rect.y));
                        }
                    }),
                )
                // 左侧：片名 + 集数（已去除返回按钮与技术后缀）
                .child({
                    let mut title_col = div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .pt_0p5()
                        .max_w(px((vw - 320.0).max(160.0)))
                        .child(
                            div()
                                .text_lg()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .child(title),
                        );
                    if !meta_line.is_empty() {
                        title_col = title_col.child(
                            div()
                                .text_xs()
                                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .child(meta_line),
                        );
                    }
                    title_col
                })
                // 中部弹性占位（拖拽已由整条 top_scrim 统一承载）
                .child(div().flex_1().h(px(52.)))
                // 右侧：截图 + 诊断 + Google TV 极简窗口控制胶囊（PiP 模式自动精简）
                .child({
                    let mut right_bar = div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        });

                    if !pip {
                        right_bar = right_bar.child(
                            gtv_circle_btn("btn-shot", 36.0, false)
                                .child(IconName::Camera)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    take_screenshot_now(&this.shared, &this.mpv);
                                    cx.notify();
                                })),
                        );
                    } else {
                        right_bar = right_bar.child(
                            gtv_circle_btn("btn-pip-top", 32.0, true)
                                .child(IconName::PictureInPicture2)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.host.toggle_pip();
                                    cx.notify();
                                })),
                        );
                    }

                    let mut right_col = div()
                        .flex()
                        .flex_col()
                        .items_end()
                        .gap_1p5()
                        .child(right_bar.child(
                            div()
                                .h(px(if pip { 32.0 } else { 36.0 }))
                                .p(px(2.))
                                .gap(px(2.))
                                .rounded_full()
                                .bg(rgba(0x1719_1EC8))
                                .border_1()
                                .border_color(rgba(0xFFFF_FF1E))
                                .flex()
                                .items_center()
                                .occlude()
                                .child(
                                    win_ctrl_btn("pwc-min", IconName::WindowMinimize, false)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.host.minimize();
                                        })),
                                )
                                .child(
                                    win_ctrl_btn(
                                        "pwc-max",
                                        if maximized || fullscreen || pip {
                                            IconName::WindowRestore
                                        } else {
                                            IconName::WindowMaximize
                                        },
                                        false,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.host.toggle_maximize();
                                        this.touch_activity();
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    win_ctrl_btn("pwc-close", IconName::WindowClose, true)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.run_cmd(PlayerControlCommand::Shutdown);
                                            cx.notify();
                                        })),
                                ),
                        ));
                    if !pip {
                        right_col = right_col.child(
                            div()
                                .pr(px(4.))
                                .child(osd_shadow_text(format_cache_speed(cache_speed_bps))),
                        );
                    }
                    right_col
                });

            root = root.child(top_scrim);
        }

        // 5. 错误提示胶囊（可点击关闭）
        if let Some(err) = last_error {
            root = root.child(
                div()
                    .id("player-error-banner")
                    .absolute()
                    .left(px(28.))
                    .top(px(if osd_visible { 80.0 } else { 18.0 }))
                    .px_4()
                    .py_2()
                    .rounded_2xl()
                    .bg(rgba(0x7F1D_1DE0))
                    .border_1()
                    .border_color(rgba(0xFCA5_A555))
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .text_xs()
                    .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                    .cursor_pointer()
                    .occlude()
                    .child(err)
                    .child(IconName::X)
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        if let Ok(mut st) = this.shared.lock() {
                            st.last_error = None;
                            st.touch_activity();
                            st.bump_rev();
                        }
                        cx.notify();
                    })),
            );
        }

        // 7. 底部全幅沉浸式 Google TV 控制栏（仅交互模式显示，无方框卡片）
        if osd_visible {
            let remaining_str = if dur > 0.1 {
                format!(
                    "-{} / {}",
                    Self::format_time((dur - pos).max(0.0)),
                    Self::format_time(dur)
                )
            } else {
                "00:00".to_string()
            };

            let effective_vol = if self.vol_dragging {
                self.vol_drag_value.unwrap_or(volume)
            } else {
                volume
            };
            let vol_pct = effective_vol.round().clamp(0.0, MAX_VOLUME_PCT) as i32;
            let vol_icon = if muted || vol_pct == 0 {
                IconName::VolumeX
            } else if vol_pct < 50 {
                IconName::Volume1
            } else {
                IconName::Volume2
            };
            let vol_slider_ratio = if muted {
                0.0_f32
            } else {
                (effective_vol.clamp(0.0, 100.0) / 100.0) as f32
            };
            let vol_boost_ratio = if muted || effective_vol <= 100.0 {
                0.0_f32
            } else {
                ((effective_vol - 100.0) / 100.0).clamp(0.0, 1.0) as f32
            };
            let vol_slider_w = 96.0_f32;
            let vol_fill_w = vol_slider_w * vol_slider_ratio;
            let vol_boost_w = vol_slider_w * vol_boost_ratio;
            let vol_knob_x = (vol_fill_w - 6.0).clamp(0.0, vol_slider_w - 12.0);
            let vol_is_boosted = !muted && vol_pct > 100;
            let vol_show_readout = self.vol_dragging
                || vol_is_boosted
                || self
                    .vol_scroll_hint_until
                    .is_some_and(|t| Instant::now() < t);
            let vol_readout = if muted {
                "静音".to_string()
            } else {
                format!("{vol_pct}%")
            };

            let episodes_active = self.active_popover == Some(PlayerPopover::Episodes);
            let audio_active = self.active_popover == Some(PlayerPopover::Audio);
            let sub_active = self.active_popover == Some(PlayerPopover::Subtitles);
            let speed_active =
                self.active_popover == Some(PlayerPopover::Speed) || (speed - 1.0).abs() > 0.01;
            let dm_active = self.active_popover == Some(PlayerPopover::Danmaku)
                || (danmaku_enabled && (danmaku_pool_count > 0 || danmaku_count > 0));
            let settings_active = self.active_popover == Some(PlayerPopover::Settings)
                || anime4k != Anime4kPreset::Off
                || hdr_mode != HdrMode::AutoPassthrough
                || scale_mode != VideoScaleMode::Fit
                || skip_mode == SkipMarkerMode::Auto;

            let dm_icon = if !danmaku_enabled {
                IconName::MessageSquareOff
            } else {
                IconName::MessageSquare
            };

            let bottom_scrim = div()
                .id("player-bottom-scrim")
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .pt(px(56.))
                .pb(px(26.))
                .px(px(SCRUB_PAD_X))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(rgba(0x0E0F_1200), 0.0),
                    linear_color_stop(rgba(0x0E0F_12EE), 1.0),
                ))
                .flex()
                .flex_col()
                .gap_1p5()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                // 时间标签行
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_xs()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                                .child(Self::format_time(display_pos)),
                        )
                        .child(
                            div()
                                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                                .child(remaining_str),
                        ),
                )
                // 弹幕密度热力图（非 PiP 且有热力数据时在进度条正上方呈现平滑曲线）
                .child({
                    let has_heatmap = !pip && danmaku_heatmap.iter().any(|&v| v > 0.01);
                    if has_heatmap {
                        let buckets = danmaku_heatmap.len().max(1);
                        let mut strip = div()
                            .w_full()
                            .h(px(22.))
                            .flex()
                            .items_end()
                            .gap(px(0.));
                        for (idx, &val) in danmaku_heatmap.iter().enumerate() {
                            let h = (val * 20.0).max(1.5);
                            let frac = (idx as f32 + 0.5) / buckets as f32;
                            let color = if frac <= progress_ratio {
                                rgba(0xF1F3_F472)
                            } else {
                                rgba(0xFFFF_FF2E)
                            };
                            strip = strip.child(
                                div()
                                    .flex_1()
                                    .h(px(h))
                                    .rounded_t_sm()
                                    .bg(color),
                            );
                        }
                        strip
                    } else {
                        div().h(px(0.))
                    }
                })
                // 可点击精准跳转 + 悬停时间气泡 Google TV 纯白进度条
                .child(
                    div()
                        .id("gtv-scrub-bar")
                        .relative()
                        .w_full()
                        .h(px(22.))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .occlude()
                        .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                            let mx = f32::from(ev.position.x);
                            let ratio = ((mx - SCRUB_PAD_X) / bar_w).clamp(0.0, 1.0);
                            if this
                                .scrub_hover_ratio
                                .map(|r| (r - ratio).abs() > 0.002)
                                .unwrap_or(true)
                            {
                                this.scrub_hover_ratio = Some(ratio);
                                this.touch_activity();
                                cx.notify();
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if dur > 0.1 {
                                    let click_x = f32::from(ev.position.x);
                                    let ratio = ((click_x - SCRUB_PAD_X) / bar_w).clamp(0.0, 1.0);
                                    this.scrub_dragging = true;
                                    this.scrub_drag_ratio = Some(ratio);
                                    this.scrub_hover_ratio = Some(ratio);
                                    this.touch_activity();
                                    cx.notify();
                                } else {
                                    this.touch_activity();
                                }
                            }),
                        )
                        .child({
                            let active_ratio = if self.scrub_dragging {
                                self.scrub_drag_ratio.or(self.scrub_hover_ratio)
                            } else {
                                self.scrub_hover_ratio
                            };
                            if let Some(hr) = active_ratio
                                && dur > 0.1
                                && !pip
                            {
                                let hover_sec = hr as f64 * dur;
                                let ch_title = if show_chapters {
                                    chapters
                                        .iter()
                                        .rev()
                                        .find(|c| {
                                            c.start_sec <= hover_sec + 0.25
                                                && !c.name.trim().is_empty()
                                        })
                                        .map(|c| c.name.trim())
                                } else {
                                    None
                                };
                                let tip_text = if let Some(ct) = ch_title {
                                    format!("{} · {ct}", Self::format_time(hover_sec))
                                } else {
                                    Self::format_time(hover_sec)
                                };
                                let mut thumb_path_opt: Option<PathBuf> = None;
                                if show_trickplay
                                    && let Some(ref tp) = trickplay_info
                                    && tp.thumbnail_count > 0
                                    && tp.interval_ms > 0
                                {
                                    let raw_idx =
                                        ((hover_sec * 1000.0) / tp.interval_ms as f64).floor()
                                            as u32;
                                    let thumb_idx = raw_idx.min(tp.thumbnail_count - 1);
                                    if let Some(p) = trickplay_thumbs.get(&thumb_idx) {
                                        thumb_path_opt = Some(p.clone());
                                    } else if let Ok(mut st) = self.shared.lock() {
                                        st.request_trickplay_thumb(thumb_idx);
                                    }
                                }
                                let est_w: f32 = (tip_text
                                    .chars()
                                    .map(|c| if c.is_ascii() { 7.5 } else { 13.0 })
                                    .sum::<f32>()
                                    + 28.0)
                                    .clamp(60.0, (bar_w * 0.65).max(80.0));
                                let group_w = if thumb_path_opt.is_some() {
                                    est_w.max(184.0)
                                } else {
                                    est_w
                                };
                                let tip_x = (hr * bar_w - group_w * 0.5)
                                    .clamp(0.0, (bar_w - group_w).max(0.0));
                                let mut preview = div()
                                    .absolute()
                                    .bottom(px(28.))
                                    .left(px(tip_x))
                                    .w(px(group_w))
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap_1p5();
                                if let Some(tp_path) = thumb_path_opt {
                                    preview = preview.child(
                                        div()
                                            .w(px(180.))
                                            .h(px(101.))
                                            .rounded_xl()
                                            .overflow_hidden()
                                            .bg(rgba(0x0E0F_12EE))
                                            .border_1()
                                            .border_color(rgba(0xFFFF_FF30))
                                            .child(
                                                img(tp_path)
                                                    .size_full()
                                                    .rounded_xl()
                                                    .object_fit(ObjectFit::Cover),
                                            ),
                                    );
                                }
                                preview.child(
                                    div()
                                        .px_3()
                                        .py_1()
                                        .rounded_full()
                                        .bg(rgba(0x0E0F_12E6))
                                        .border_1()
                                        .border_color(rgba(0xFFFF_FF28))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .whitespace_nowrap()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                                        .child(tip_text),
                                )
                            } else {
                                div()
                            }
                        })
                        .child({
                            let mut track = div()
                                .relative()
                                .w_full()
                                .h(px(track_h))
                                .rounded_full()
                                .bg(rgba(0xFFFF_FF24))
                                // 缓存浅色指示条
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .h_full()
                                        .w(px(cache_px))
                                        .rounded_full()
                                        .bg(rgba(0xFFFF_FF64)),
                                )
                                // 已播放纯白进度条
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .h_full()
                                        .w(px(fill_px))
                                        .rounded_full()
                                        .bg(rgba(GTV_PILL_WHITE_RGBA)),
                                );

                            // 章节节点分割刻度（受「显示章节标记」开关控制）
                            if show_chapters && dur > 1.0 && !chapters.is_empty() {
                                for ch in &chapters {
                                    if ch.start_sec <= 0.5 || ch.start_sec >= dur - 0.5 {
                                        continue;
                                    }
                                    let frac = (ch.start_sec / dur).clamp(0.0, 1.0) as f32;
                                    let mx = (frac * bar_w - 1.0).clamp(1.0, (bar_w - 3.0).max(1.0));
                                    let tick_color = if frac <= cache_ratio {
                                        rgba(0x0E0F_12CC)
                                    } else {
                                        rgba(0xFFFF_FFAA)
                                    };
                                    track = track.child(
                                        div()
                                            .absolute()
                                            .top_0()
                                            .left(px(mx))
                                            .w(px(2.))
                                            .h_full()
                                            .bg(tick_color),
                                    );
                                }
                            }

                            track.child(
                                div()
                                    .absolute()
                                    .top(px(knob_top))
                                    .left(px(knob_x))
                                    .w(px(14.))
                                    .h(px(14.))
                                    .rounded_full()
                                    .bg(rgba(GTV_PILL_WHITE_RGBA))
                                    .border_2()
                                    .border_color(rgba(0x0E0F_12AA)),
                            )
                        }),
                )
                // 控制按钮行
                .child(
                    div()
                        .pt_2()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        // 左侧核心播控：上一集 / 播放暂停 / 下一集 / 音量
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2p5()
                                .child(
                                    gtv_ep_circle_btn("btn-prev", 40.0, has_prev_episode)
                                        .child(IconName::SkipBack)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            if has_prev_episode
                                                && let Ok(mut st) = this.shared.lock()
                                            {
                                                st.request_episode_delta(-1);
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    div()
                                        .id("btn-play")
                                        .w(px(50.))
                                        .h(px(50.))
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .bg(rgba(GTV_PILL_WHITE_RGBA))
                                        .text_color(rgba(GTV_INK_DARK_RGBA))
                                        .cursor_pointer()
                                        .occlude()
                                        .hover(|s| s.bg(rgba(0xFFFF_FFFF)))
                                        .child(if paused {
                                            IconName::Play
                                        } else {
                                            IconName::Pause
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.run_cmd(PlayerControlCommand::TogglePause);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    gtv_ep_circle_btn("btn-next", 40.0, has_next_episode)
                                        .child(IconName::SkipForward)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            if has_next_episode
                                                && let Ok(mut st) = this.shared.lock()
                                            {
                                                st.request_episode_delta(1);
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child({
                                    let vol_bounds_store = Rc::clone(&self.vol_track_bounds);
                                    let mut vol_area = div()
                                        .id("vol-control-area")
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            gtv_ghost_icon_btn("btn-mute", 34.0, false)
                                                .child(vol_icon)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.toggle_mute();
                                                    cx.notify();
                                                })),
                                        );
                                    if !pip {
                                        vol_area = vol_area.child(
                                            div()
                                                .id("vol-slider-hit")
                                                .relative()
                                                .w(px(vol_slider_w))
                                                .h(px(28.))
                                                .flex()
                                                .items_center()
                                                .cursor_pointer()
                                                .occlude()
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                                        cx.stop_propagation();
                                                        this.vol_dragging = true;
                                                        this.update_volume_from_window_x(f32::from(
                                                            ev.position.x,
                                                        ));
                                                        cx.notify();
                                                    }),
                                                )
                                                .child(
                                                    canvas(
                                                        move |bounds, _, _| {
                                                            *vol_bounds_store.borrow_mut() = Some((
                                                                f32::from(bounds.origin.x),
                                                                f32::from(bounds.size.width),
                                                            ));
                                                        },
                                                        |_, _, _, _| {},
                                                    )
                                                    .absolute()
                                                    .inset_0(),
                                                )
                                                .child({
                                                    let mut bar = div()
                                                        .relative()
                                                        .w_full()
                                                        .h(px(4.))
                                                        .rounded_full()
                                                        .bg(rgba(0xFFFF_FF30))
                                                        .child(
                                                            div()
                                                                .absolute()
                                                                .top_0()
                                                                .left_0()
                                                                .h_full()
                                                                .w(px(vol_fill_w))
                                                                .rounded_full()
                                                                .bg(rgba(GTV_PILL_WHITE_RGBA)),
                                                        );
                                                    if vol_boost_w > 0.5 {
                                                        bar = bar.child(
                                                            div()
                                                                .absolute()
                                                                .top_0()
                                                                .left_0()
                                                                .h_full()
                                                                .w(px(vol_boost_w))
                                                                .rounded_full()
                                                                .bg(rgba(0xFBBF_24FF)),
                                                        );
                                                    }
                                                    bar.child(
                                                        div()
                                                            .absolute()
                                                            .top(px(-4.))
                                                            .left(px(vol_knob_x))
                                                            .w(px(12.))
                                                            .h(px(12.))
                                                            .rounded_full()
                                                            .bg(if vol_is_boosted {
                                                                rgba(0xFBBF_24FF)
                                                            } else {
                                                                rgba(GTV_PILL_WHITE_RGBA)
                                                            }),
                                                    )
                                                }),
                                        );
                                        if vol_show_readout {
                                            vol_area = vol_area.child(
                                                div()
                                                    .min_w(px(38.))
                                                    .text_xs()
                                                    .font_weight(if vol_is_boosted {
                                                        FontWeight::SEMIBOLD
                                                    } else {
                                                        FontWeight::NORMAL
                                                    })
                                                    .text_color(if vol_is_boosted {
                                                        rgba(0xFBBF_24FF)
                                                    } else {
                                                        rgba(GTV_TEXT_SECONDARY_RGBA)
                                                    })
                                                    .child(vol_readout),
                                            );
                                        }
                                    }
                                    vol_area
                                }),
                        )
                        // 右侧极简无框纯图标快捷按钮 + 画中画 + 全屏
                        .child({
                            let mut right_pills = div().flex().items_center().gap_1p5();
                            if !pip {
                                if episodes.len() > 1 {
                                    right_pills = right_pills.child(
                                        gtv_ghost_icon_btn("btn-episodes", 38.0, episodes_active)
                                            .child(IconName::ListVideo)
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.toggle_popover(PlayerPopover::Episodes, cx);
                                                }),
                                            ),
                                    );
                                }
                                right_pills = right_pills
                                    .child(
                                        gtv_ghost_icon_btn("btn-audio", 38.0, audio_active)
                                            .child(IconName::AudioLines)
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.toggle_popover(PlayerPopover::Audio, cx);
                                                }),
                                            ),
                                    )
                                    .child(
                                        gtv_ghost_icon_btn("btn-sub", 38.0, sub_active)
                                            .child(IconName::Captions)
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.toggle_popover(
                                                        PlayerPopover::Subtitles,
                                                        cx,
                                                    );
                                                }),
                                            ),
                                    )
                                    .child(
                                        gtv_ghost_icon_btn("btn-speed", 38.0, speed_active)
                                            .child(IconName::Gauge)
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.toggle_popover(PlayerPopover::Speed, cx);
                                                }),
                                            ),
                                    )
                                    .child(
                                        gtv_ghost_icon_btn("btn-dm", 38.0, dm_active)
                                            .child(dm_icon)
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.toggle_popover(PlayerPopover::Danmaku, cx);
                                                }),
                                            ),
                                    )
                                    .child(
                                        gtv_ghost_icon_btn("btn-settings", 38.0, settings_active)
                                            .child(IconName::Settings)
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.toggle_popover(PlayerPopover::Settings, cx);
                                                }),
                                            ),
                                    );
                            }
                            right_pills
                                .child(
                                    gtv_ghost_icon_btn("btn-pip", if pip { 32.0 } else { 38.0 }, pip)
                                        .child(IconName::PictureInPicture2)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.active_popover = None;
                                            this.host.toggle_pip();
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    gtv_ghost_icon_btn(
                                        "btn-fs",
                                        if pip { 32.0 } else { 38.0 },
                                        false,
                                    )
                                    .child(if fullscreen {
                                        IconName::Minimize
                                    } else {
                                        IconName::Maximize
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.run_cmd(PlayerControlCommand::ToggleFullscreen);
                                        cx.notify();
                                    })),
                                )
                        }),
                );

            root = root.child(bottom_scrim);

            // 7.5 右下角「跳过片头 / 跳过片尾」高对比纯白悬浮药丸（仅 Manual/Auto 模式显示）
            if !pip
                && skip_mode != SkipMarkerMode::Off
                && self.active_popover.is_none()
                && let Some(seg) = active_skip
            {
                let skip_label = match seg.kind {
                    SkipSegmentKind::Intro => "跳过片头 (S)",
                    SkipSegmentKind::Outro => "跳过片尾 (S)",
                };
                root = root.child(
                    div()
                        .id("btn-skip-segment")
                        .absolute()
                        .right(px(SCRUB_PAD_X))
                        .bottom(px(136.))
                        .h(px(38.))
                        .px_4()
                        .rounded_full()
                        .bg(rgba(GTV_PILL_WHITE_RGBA))
                        .border_1()
                        .border_color(rgba(0xFFFF_FFFF))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgba(GTV_INK_DARK_RGBA))
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .cursor_pointer()
                        .occlude()
                        .hover(|s| s.bg(rgba(0xFFFF_FFFF)))
                        .child(IconName::FastForward)
                        .child(skip_label)
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            skip_active_segment(
                                &this.shared,
                                &this.mpv,
                                &this.host,
                                this.shader_dir.as_ref(),
                            );
                            cx.notify();
                        })),
                );
            }

            // 8. 浮动 Google TV 快捷设置抽屉（可滚动 + 小窗自适应限高）
            if !pip
                && let Some(pop) = self.active_popover
            {
                let panel_w = match pop {
                    PlayerPopover::Episodes | PlayerPopover::Subtitles => 320.0,
                    PlayerPopover::Audio => 300.0,
                    PlayerPopover::Settings => match self.settings_page {
                        PlayerSettingsPage::Root => 272.0,
                        PlayerSettingsPage::Quality
                        | PlayerSettingsPage::Anime4k
                        | PlayerSettingsPage::HdrAndRoutes => 328.0,
                        PlayerSettingsPage::Subtitles => 340.0,
                        _ => 292.0,
                    },
                    PlayerPopover::Speed | PlayerPopover::Danmaku => 248.0,
                };
                let max_panel_h = (vh - 180.0).max(200.0);
                let mut scroll_body = div()
                    .w_full()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .on_scroll(cx.listener(|this, ev: &ScrollEvent, window, cx| {
                        match ev.delta {
                            ScrollDelta::Lines(lines) => {
                                if lines.y.abs() > 0.001 {
                                    let dy = f32::from(ev.delta.pixel_delta(window.line_height()).y);
                                    this.add_popover_scroll_delta(dy * 2.2);
                                    this.touch_activity();
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            }
                            ScrollDelta::Pixels(_) => {
                                this.popover_scroll_active = false;
                                this.popover_scroll_vel = 0.0;
                                this.touch_activity();
                                cx.notify();
                            }
                        }
                    }));

                match pop {
                    PlayerPopover::Episodes => {
                        scroll_body = scroll_body.child(popover_header("选集列表"));
                        for (idx, ep) in episodes.iter().enumerate() {
                            let active = idx == current_episode_index;
                            let code = ep
                                .episode_code
                                .as_deref()
                                .filter(|s| !s.trim().is_empty())
                                .map(|c| format!("{c} · "))
                                .unwrap_or_default();
                            let label = format!("{code}{}", ep.title);
                            let hint = if ep.duration_sec > 1.0 {
                                let dur_s = Self::format_time(ep.duration_sec);
                                if ep.played && !active {
                                    Some(format!("已看 · {dur_s}"))
                                } else {
                                    Some(dur_s)
                                }
                            } else if ep.played && !active {
                                Some("已看".to_string())
                            } else {
                                None
                            };
                            scroll_body = scroll_body.child(
                                popover_option(
                                    ElementId::Name(format!("ep-idx-{idx}").into()),
                                    label,
                                    hint,
                                    active,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Ok(mut st) = this.shared.lock() {
                                        st.request_episode_index(idx);
                                    }
                                    this.active_popover = None;
                                    cx.notify();
                                })),
                            );
                        }
                    }
                    PlayerPopover::Audio => {
                        let audio_tracks: Vec<&MpvTrack> = tracks
                            .iter()
                            .filter(|t| t.kind == MpvTrackKind::Audio)
                            .collect();

                        scroll_body = scroll_body.child(popover_header("音轨"));
                        if audio_tracks.is_empty() {
                            scroll_body = scroll_body.child(popover_empty_hint("暂无可用音轨"));
                        } else {
                            for tr in &audio_tracks {
                                let tid = tr.id;
                                let label = tr.display_label();
                                let active = tr.selected;
                                scroll_body = scroll_body.child(
                                    popover_option(
                                        ElementId::Name(format!("aid-{tid}").into()),
                                        label.clone(),
                                        None,
                                        active,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if let Err(e) = this.mpv.set_audio_track(Some(tid)) {
                                            warn!("切换音轨失败: {e}");
                                        } else if let Ok(mut st) = this.shared.lock() {
                                            st.set_toast(format!("已切换音轨: {label}"));
                                            st.touch_activity();
                                        }
                                        cx.notify();
                                    })),
                                );
                            }
                        }
                    }
                    PlayerPopover::Subtitles => {
                        let sub_tracks: Vec<&MpvTrack> = tracks
                            .iter()
                            .filter(|t| t.kind == MpvTrackKind::Sub)
                            .collect();

                        scroll_body = scroll_body.child(popover_header("主字幕"));
                        let primary_none_active =
                            !sub_tracks.iter().any(|t| t.selected && t.main_selection != Some(2));
                        scroll_body = scroll_body.child(
                            popover_option(
                                ElementId::Name("sid-off".into()),
                                "关闭主字幕",
                                None,
                                primary_none_active,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                if let Err(e) = this.mpv.set_primary_subtitle(None) {
                                    warn!("关闭主字幕失败: {e}");
                                } else if let Ok(mut st) = this.shared.lock() {
                                    st.set_toast("已关闭主字幕");
                                    st.touch_activity();
                                }
                                cx.notify();
                            })),
                        );
                        for tr in &sub_tracks {
                            let tid = tr.id;
                            let label = tr.display_label();
                            let active = tr.selected && t_is_primary(tr);
                            scroll_body = scroll_body.child(
                                popover_option(
                                    ElementId::Name(format!("sid-{tid}").into()),
                                    label.clone(),
                                    None,
                                    active,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Err(e) = this.mpv.set_primary_subtitle(Some(tid)) {
                                        warn!("切换主字幕失败: {e}");
                                    } else if let Ok(mut st) = this.shared.lock() {
                                        st.set_toast(format!("主字幕: {label}"));
                                        st.touch_activity();
                                    }
                                    cx.notify();
                                })),
                            );
                        }

                        scroll_body = scroll_body
                            .child(popover_divider())
                            .child(popover_header("副字幕（双字幕）"));
                        let secondary_none_active =
                            !sub_tracks.iter().any(|t| t.selected && t.main_selection == Some(2));
                        scroll_body = scroll_body.child(
                            popover_option(
                                ElementId::Name("ssid-off".into()),
                                "关闭副字幕",
                                None,
                                secondary_none_active,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                if let Err(e) = this.mpv.set_secondary_subtitle(None) {
                                    warn!("关闭副字幕失败: {e}");
                                } else if let Ok(mut st) = this.shared.lock() {
                                    st.set_toast("已关闭副字幕");
                                    st.touch_activity();
                                }
                                cx.notify();
                            })),
                        );
                        for tr in &sub_tracks {
                            let tid = tr.id;
                            let label = tr.display_label();
                            let active = tr.selected && tr.main_selection == Some(2);
                            scroll_body = scroll_body.child(
                                popover_option(
                                    ElementId::Name(format!("ssid-{tid}").into()),
                                    label.clone(),
                                    None,
                                    active,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Err(e) = this.mpv.set_secondary_subtitle(Some(tid)) {
                                        warn!("切换副字幕失败: {e}");
                                    } else if let Ok(mut st) = this.shared.lock() {
                                        st.set_toast(format!("副字幕: {label}"));
                                        st.touch_activity();
                                    }
                                    cx.notify();
                                })),
                            );
                        }

                        // 在线搜字幕与一键热加载
                        scroll_body = scroll_body
                            .child(popover_divider())
                            .child(popover_header("在线搜字幕"))
                            .child(
                                popover_option(
                                    ElementId::Name("online-sub-search".into()),
                                    if online_sub_loading {
                                        "正在检索字幕..."
                                    } else {
                                        "搜索中文字幕"
                                    },
                                    Some("一键热挂".into()),
                                    false,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Ok(mut st) = this.shared.lock() {
                                        st.request_search_online_subtitles("chi");
                                    }
                                    cx.notify();
                                })),
                            );
                        if let Some(err) = online_sub_error {
                            scroll_body = scroll_body.child(
                                div()
                                    .px_3()
                                    .py_1()
                                    .text_xs()
                                    .text_color(rgba(0xFCA5_A5FF))
                                    .child(err),
                            );
                        }
                        for (idx, sub_item) in online_subtitles.iter().take(6).enumerate() {
                            let item_clone = sub_item.clone();
                            let hint = Some(format!("{} · {}", sub_item.format.to_uppercase(), sub_item.source));
                            scroll_body = scroll_body.child(
                                popover_option(
                                    ElementId::Name(format!("osub-{idx}").into()),
                                    sub_item.title.clone(),
                                    hint,
                                    false,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Ok(mut st) = this.shared.lock() {
                                        st.request_download_online_subtitle(item_clone.clone());
                                    }
                                    cx.notify();
                                })),
                            );
                        }
                    }
                    PlayerPopover::Settings => {
                        match self.settings_page {
                            PlayerSettingsPage::Root => {
                                let hdr_label = if routes.len() > 1 {
                                    "画质与线路"
                                } else {
                                    "HDR 与画面"
                                };
                                scroll_body = scroll_body
                                    .child(
                                        div()
                                            .px_3()
                                            .pt_1p5()
                                            .pb_2()
                                            .text_base()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                                            .child("设置"),
                                    )
                                    .child(
                                        settings_menu_row(
                                            "set-quality",
                                            "播放画质",
                                            Some(if is_transcoding {
                                                format!("{} · 转码", playback_quality.display_name())
                                            } else {
                                                playback_quality.display_name().to_string()
                                            }),
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.settings_page = PlayerSettingsPage::Quality;
                                            this.reset_popover_scroll();
                                            this.touch_activity();
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        settings_menu_row(
                                            "set-scale",
                                            "缩放模式",
                                            Some(scale_mode.display_name().to_string()),
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.settings_page = PlayerSettingsPage::ScaleMode;
                                            this.reset_popover_scroll();
                                            this.touch_activity();
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        settings_menu_row(
                                            "set-a4k",
                                            "Anime4K",
                                            Some(anime4k.display_name().to_string()),
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.settings_page = PlayerSettingsPage::Anime4k;
                                            this.reset_popover_scroll();
                                            this.touch_activity();
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        settings_menu_row(
                                            "set-hdr",
                                            hdr_label,
                                            Some(hdr_mode.display_name().to_string()),
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.settings_page = PlayerSettingsPage::HdrAndRoutes;
                                            this.reset_popover_scroll();
                                            this.touch_activity();
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        settings_toggle_row(
                                            "set-autoskip",
                                            "跳过片头/片尾",
                                            skip_mode == SkipMarkerMode::Auto,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            if let Ok(mut st) = this.shared.lock() {
                                                st.skip_mode = match st.skip_mode {
                                                    SkipMarkerMode::Auto => SkipMarkerMode::Manual,
                                                    SkipMarkerMode::Manual | SkipMarkerMode::Off => {
                                                        SkipMarkerMode::Auto
                                                    }
                                                };
                                                let enabled = st.skip_mode == SkipMarkerMode::Auto;
                                                st.set_toast(if enabled {
                                                    "已开启自动跳过片头/片尾"
                                                } else {
                                                    "已切换为手动跳过片头/片尾"
                                                });
                                                st.touch_activity();
                                            }
                                            cx.notify();
                                        })),
                                    )
                                    .child(popover_divider())
                                    .child(
                                        settings_menu_row("set-sub", "字幕设置", None).on_click(
                                            cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.settings_page = PlayerSettingsPage::Subtitles;
                                                this.reset_popover_scroll();
                                                this.touch_activity();
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        settings_menu_row("set-dm", "弹幕设置", None).on_click(
                                            cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.settings_page = PlayerSettingsPage::Danmaku;
                                                this.reset_popover_scroll();
                                                this.touch_activity();
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        settings_toggle_row(
                                            "set-stats",
                                            "统计信息",
                                            self.show_stats_hud,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.toggle_stats_overlay();
                                            cx.notify();
                                        })),
                                    );
                            }
                            PlayerSettingsPage::Quality => {
                                scroll_body = scroll_body.child(
                                    settings_back_header("set-back-quality", "播放画质").on_click(
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.settings_page = PlayerSettingsPage::Root;
                                            this.reset_popover_scroll();
                                            this.touch_activity();
                                            cx.notify();
                                        }),
                                    ),
                                );
                                for &q in PlaybackQuality::ALL {
                                    let active = playback_quality == q;
                                    scroll_body = scroll_body.child(
                                        popover_option(
                                            ElementId::Name(format!("qual-{q:?}").into()),
                                            q.display_name(),
                                            Some(q.description().into()),
                                            active,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            if !active && let Ok(mut st) = this.shared.lock() {
                                                let cur = st.position_sec;
                                                st.request_switch_quality(q, cur);
                                            }
                                            this.active_popover = None;
                                            this.settings_page = PlayerSettingsPage::Root;
                                            cx.notify();
                                        })),
                                    );
                                }
                            }
                            PlayerSettingsPage::ScaleMode => {
                                scroll_body = scroll_body.child(
                                    settings_back_header("set-back-scale", "缩放模式").on_click(
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.settings_page = PlayerSettingsPage::Root;
                                            this.reset_popover_scroll();
                                            this.touch_activity();
                                            cx.notify();
                                        }),
                                    ),
                                );
                                for &mode in VideoScaleMode::ALL {
                                    let active = scale_mode == mode;
                                    scroll_body = scroll_body.child(
                                        popover_option(
                                            ElementId::Name(format!("scale-{mode:?}").into()),
                                            mode.display_name(),
                                            None,
                                            active,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            if let Err(e) = this.mpv.set_scale_mode(mode) {
                                                warn!("切换缩放模式失败: {e}");
                                            } else if let Ok(mut st) = this.shared.lock() {
                                                st.scale_mode = mode;
                                                st.notify_scale_mode_changed(mode);
                                                st.set_toast(format!(
                                                    "缩放模式: {}",
                                                    mode.display_name()
                                                ));
                                                st.touch_activity();
                                            }
                                            cx.notify();
                                        })),
                                    );
                                }
                            }
                            PlayerSettingsPage::Anime4k => {
                                scroll_body = scroll_body.child(
                                    settings_back_header("set-back-a4k", "Anime4K").on_click(
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.settings_page = PlayerSettingsPage::Root;
                                            this.reset_popover_scroll();
                                            this.touch_activity();
                                            cx.notify();
                                        }),
                                    ),
                                );
                                for &preset in Anime4kPreset::ALL {
                                    let active = anime4k == preset;
                                    let hint = Some(preset.description().to_string());
                                    scroll_body = scroll_body.child(
                                        popover_option(
                                            ElementId::Name(format!("a4k-{preset:?}").into()),
                                            preset.display_name(),
                                            hint,
                                            active,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.run_cmd(PlayerControlCommand::SetAnime4k(preset));
                                            cx.notify();
                                        })),
                                    );
                                }
                            }
                            PlayerSettingsPage::HdrAndRoutes => {
                                let back_title = if routes.len() > 1 {
                                    "画质与线路"
                                } else {
                                    "HDR 与画面"
                                };
                                scroll_body = scroll_body
                                    .child(
                                        settings_back_header("set-back-hdr", back_title).on_click(
                                            cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.settings_page = PlayerSettingsPage::Root;
                                                this.reset_popover_scroll();
                                                this.touch_activity();
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(popover_header("HDR 色彩模式"));
                                for &mode in &[HdrMode::AutoPassthrough, HdrMode::ForceSdrToneMap] {
                                    let active = hdr_mode == mode;
                                    scroll_body = scroll_body.child(
                                        popover_option(
                                            ElementId::Name(format!("hdr-{mode:?}").into()),
                                            mode.display_name(),
                                            Some(mode.description().to_string()),
                                            active,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            if let Err(e) = this.mpv.set_hdr_mode(mode) {
                                                warn!("切换 HDR 色彩模式失败: {e}");
                                            } else if let Ok(mut st) = this.shared.lock() {
                                                st.hdr_mode = mode;
                                                st.set_toast(format!(
                                                    "HDR 色彩: {}",
                                                    mode.display_name()
                                                ));
                                                st.touch_activity();
                                            }
                                            cx.notify();
                                        })),
                                    );
                                }

                                if routes.len() > 1 {
                                    scroll_body = scroll_body
                                        .child(popover_divider())
                                        .child(popover_header("播放线路热切"));
                                    for r in &routes {
                                        let rid = r.route_id.clone();
                                        let hint = r.latency_ms.map(|ms| format!("{ms}ms"));
                                        let active = r.is_active;
                                        scroll_body = scroll_body.child(
                                            popover_option(
                                                ElementId::Name(format!("route-{rid}").into()),
                                                r.label.clone(),
                                                hint,
                                                active,
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                if !active && let Ok(mut st) = this.shared.lock() {
                                                    let cur = st.position_sec;
                                                    st.request_switch_route(rid.clone(), cur);
                                                }
                                                this.active_popover = None;
                                                this.settings_page = PlayerSettingsPage::Root;
                                                cx.notify();
                                            })),
                                        );
                                    }
                                }
                            }
                            PlayerSettingsPage::Subtitles => {
                                let fonts = if matches!(
                                    self.sub_open_dropdown,
                                    Some(SubDropdownKind::Font)
                                ) {
                                    Some(
                                        self.installed_fonts
                                            .get_or_insert_with(|| collect_subtitle_fonts(cx))
                                            .clone(),
                                    )
                                } else {
                                    None
                                };
                                let sub_open_dd = self.sub_open_dropdown;
                                let sub_bounds = self.sub_slider_bounds.clone();
                                scroll_body = append_subtitle_settings_panel(
                                    scroll_body,
                                    subtitle_active_preset,
                                    &active_subtitle_style,
                                    sub_delay_sec,
                                    sub_open_dd,
                                    fonts,
                                    sub_bounds,
                                    cx,
                                );
                            }
                            PlayerSettingsPage::Danmaku => {
                                scroll_body = scroll_body.child(
                                    settings_back_header("set-back-dm", "弹幕设置").on_click(
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.settings_page = PlayerSettingsPage::Root;
                                            this.reset_popover_scroll();
                                            this.touch_activity();
                                            cx.notify();
                                        }),
                                    ),
                                );
                                scroll_body = append_danmaku_controls(
                                    scroll_body,
                                    danmaku_enabled,
                                    danmaku_pool_count,
                                    &danmaku_source_name,
                                    danmaku_offset_sec,
                                    danmaku_area_label,
                                    danmaku_opacity_pct,
                                    &danmaku_filter_cfg,
                                    cx,
                                );
                            }
                        }
                    }
                    PlayerPopover::Speed => {
                        scroll_body = scroll_body.child(popover_header("播放倍速"));
                        for &spd in SPEED_PRESETS {
                            let active = (speed - spd).abs() < 0.01;
                            scroll_body = scroll_body.child(
                                popover_option(
                                    ElementId::Name(format!("spd-{}", (spd * 100.0) as u32).into()),
                                    Self::format_speed(spd),
                                    None,
                                    active,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.run_cmd(PlayerControlCommand::SetSpeed(spd));
                                    this.active_popover = None;
                                    cx.notify();
                                })),
                            );
                        }
                    }
                    PlayerPopover::Danmaku => {
                        scroll_body = append_danmaku_controls(
                            scroll_body,
                            danmaku_enabled,
                            danmaku_pool_count,
                            &danmaku_source_name,
                            danmaku_offset_sec,
                            danmaku_area_label,
                            danmaku_opacity_pct,
                            &danmaku_filter_cfg,
                            cx,
                        );
                    }
                }

                let scroll_container = div()
                    .id("player-popover-scroll")
                    .w_full()
                    .max_h(px((max_panel_h - 20.0).max(180.0)))
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.popover_scroll_handle)
                    .child(scroll_body);

                let pop_bounds_store = Rc::clone(&self.popover_bounds);
                let panel = div()
                    .id("player-popover")
                    .absolute()
                    .right(px(SCRUB_PAD_X))
                    .bottom(px(124.))
                    .w(px(panel_w))
                    .max_h(px(max_panel_h))
                    .p_2p5()
                    .rounded_2xl()
                    .bg(rgba(0x1719_1EF4))
                    .border_1()
                    .border_color(rgba(0xFFFF_FF22))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                        if this.active_popover == Some(pop) {
                            this.active_popover = None;
                            this.settings_page = PlayerSettingsPage::Root;
                            this.sub_open_dropdown = None;
                            this.sub_slider_dragging = None;
                            this.popover_closed_at = Some((pop, Instant::now()));
                            this.touch_activity();
                            cx.notify();
                        }
                    }))
                    .on_scroll(|_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                *pop_bounds_store.borrow_mut() = Some(bounds);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(scroll_container);

                root = root.child(panel);
            }

            // 9. 窗口态右下角极简缩放热区（非全屏、非最大化）
            if !fullscreen && !maximized {
                root = root.child(
                    div()
                        .id("player-resize-br")
                        .absolute()
                        .right_0()
                        .bottom_0()
                        .w(px(14.))
                        .h(px(14.))
                        .cursor_nwse_resize()
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.touch_activity();
                                if let (Some((sx, sy)), Some(rect)) = (
                                    cursor_pos_screen(),
                                    window_rect_screen(this.host.hwnd()),
                                ) {
                                    this.window_resize = Some((sx, sy, rect.width, rect.height));
                                }
                            }),
                        ),
                );
            }
        }

        root
    }
}

/// 播放器底部极简无框纯图标按钮（透明无边框，悬停浮现柔和圆晕，激活态浅白圆底）
fn gtv_ghost_icon_btn(id: &'static str, size_px: f32, active: bool) -> Stateful<Div> {
    let base = div()
        .id(id)
        .w(px(size_px))
        .h(px(size_px))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .text_base()
        .cursor_pointer()
        .occlude();

    if active {
        base.bg(rgba(0xFFFF_FF2C))
            .text_color(rgba(0xFFFF_FFFF))
            .hover(|s| s.bg(rgba(0xFFFF_FF3C)))
    } else {
        base.bg(rgba(0x0000_0000))
            .text_color(rgba(0xF1F3_F4E8))
            .hover(|s| s.bg(rgba(0xFFFF_FF1E)).text_color(rgba(0xFFFF_FFFF)))
    }
}

/// Google TV 暗炭黑磨砂圆形按钮（选中态切换为纯白黑图标，每个 Div 仅调用一次 .hover）
fn gtv_circle_btn(id: &'static str, size_px: f32, active: bool) -> Stateful<Div> {
    let base = div()
        .id(id)
        .w(px(size_px))
        .h(px(size_px))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .border_2()
        .cursor_pointer()
        .occlude();

    if active {
        base.bg(rgba(GTV_PILL_WHITE_RGBA))
            .border_color(rgba(GTV_PILL_WHITE_RGBA))
            .text_color(rgba(GTV_INK_DARK_RGBA))
            .hover(|s| s.bg(rgba(0xFFFF_FFFF)))
    } else {
        base.bg(rgba(0x1719_1EC8))
            .border_color(rgba(0xFFFF_FF1E))
            .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
            .hover(|s| s.bg(rgba(0x282C_36E0)).border_color(rgba(GTV_PILL_WHITE_RGBA)))
    }
}

/// 上一集 / 下一集圆形按钮（支持禁用半透明态）
fn gtv_ep_circle_btn(id: &'static str, size_px: f32, enabled: bool) -> Stateful<Div> {
    let base = div()
        .id(id)
        .w(px(size_px))
        .h(px(size_px))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .border_2()
        .occlude()
        .bg(rgba(0x1719_1EC8))
        .border_color(rgba(0xFFFF_FF1E))
        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA));

    if enabled {
        base.cursor_pointer()
            .hover(|s| s.bg(rgba(0x282C_36E0)).border_color(rgba(GTV_PILL_WHITE_RGBA)))
    } else {
        base.opacity(0.36)
    }
}

/// HillsLite 风格「设置」主菜单跳转行（右侧带值提示与右箭头，禁止加 .occlude()）
fn settings_menu_row(
    id: &'static str,
    label: &'static str,
    hint: Option<String>,
) -> Stateful<Div> {
    let mut row = div()
        .id(id)
        .w_full()
        .px_3()
        .py_2p5()
        .rounded_xl()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0xFFFF_FF18)))
        .child(div().min_w_0().flex_1().whitespace_nowrap().child(label));

    let mut right = div().flex_shrink_0().flex().items_center().gap_1p5();
    if let Some(h) = hint {
        right = right.child(
            div()
                .text_xs()
                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                .child(h),
        );
    }
    right = right.child(
        div()
            .text_xs()
            .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
            .child(IconName::ChevronRight),
    );
    row = row.child(right);
    row
}

/// HillsLite 风格「设置」主菜单开关行（右侧显示状态文本，禁止加 .occlude()）
fn settings_toggle_row(id: &'static str, label: &'static str, enabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .w_full()
        .px_3()
        .py_2p5()
        .rounded_xl()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0xFFFF_FF18)))
        .child(div().min_w_0().flex_1().whitespace_nowrap().child(label))
        .child(
            div()
                .flex_shrink_0()
                .text_xs()
                .font_weight(if enabled {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if enabled {
                    rgba(GTV_PILL_WHITE_RGBA)
                } else {
                    rgba(GTV_TEXT_SECONDARY_RGBA)
                })
                .child(if enabled { "已开启" } else { "已关闭" }),
        )
}

/// 设置子页顶部返回标题栏（禁止加 .occlude()）
fn settings_back_header(id: &'static str, title: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .w_full()
        .px_2()
        .py_1p5()
        .mb_1()
        .rounded_xl()
        .flex()
        .items_center()
        .gap_1p5()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0xFFFF_FF16)))
        .child(
            div()
                .flex_shrink_0()
                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                .child(IconName::ChevronLeft),
        )
        .child(title)
}

/// 构建单条字幕设置白色进度滑块（支持点击定位与捕获阶段丝滑拖动，禁止加 .occlude()）
fn sub_slider_row(
    kind: SubSliderKind,
    label: &'static str,
    value_text: String,
    current_val: f32,
    bounds_store: Rc<RefCell<Option<(f32, f32)>>>,
    cx: &mut Context<OverlayView>,
) -> Div {
    let (min_v, max_v, _) = kind.bounds();
    let ratio = ((current_val - min_v) / (max_v - min_v).max(1.0)).clamp(0.0, 1.0);
    let fill_pct = ratio * 100.0;
    let id_str = match kind {
        SubSliderKind::FontSize => "sub-sl-size",
        SubSliderKind::Pos => "sub-sl-pos",
        SubSliderKind::BorderSize => "sub-sl-border",
        SubSliderKind::ShadowOffset => "sub-sl-shadow",
        SubSliderKind::ScalePct => "sub-sl-scale",
    };

    div()
        .w_full()
        .px_1p5()
        .py_1()
        .flex()
        .flex_col()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                .child(label),
        )
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .id(id_str)
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h(px(22.))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.sub_open_dropdown = None;
                                this.sub_slider_dragging = Some(kind);
                                this.update_sub_slider_from_window_x(kind, f32::from(ev.position.x));
                                cx.notify();
                            }),
                        )
                        .child(
                            canvas(
                                move |bounds, _, _| {
                                    *bounds_store.borrow_mut() = Some((
                                        f32::from(bounds.origin.x),
                                        f32::from(bounds.size.width),
                                    ));
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        )
                        .child(
                            div()
                                .relative()
                                .w_full()
                                .h(px(4.))
                                .rounded_full()
                                .bg(rgba(0xFFFF_FF28))
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .h_full()
                                        .w(relative(ratio))
                                        .rounded_full()
                                        .bg(rgba(GTV_PILL_WHITE_RGBA)),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .top(px(-5.))
                                        .left(relative(fill_pct / 100.0))
                                        .ml(px(-7.))
                                        .w(px(14.))
                                        .h(px(14.))
                                        .rounded_full()
                                        .bg(rgba(GTV_PILL_WHITE_RGBA)),
                                ),
                        ),
                )
                .child(
                    div()
                        .w(px(36.))
                        .text_right()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                        .child(value_text),
                ),
        )
}

/// 完整「字幕设置」二级面板（预设 1/2、字体、同步、大小、位置、描边、阴影偏移、缩放、粗体、ASS 覆盖模式）
#[allow(clippy::too_many_arguments)]
fn append_subtitle_settings_panel(
    scroll_body: Div,
    active_preset: u8,
    style: &SubtitleStylePreset,
    sub_delay_sec: f64,
    open_dropdown: Option<SubDropdownKind>,
    installed_fonts: Option<Vec<String>>,
    slider_bounds: [Rc<RefCell<Option<(f32, f32)>>>; 5],
    cx: &mut Context<OverlayView>,
) -> Div {
    // 1. 顶部标题行：< 返回 + 字幕设置 + 预设 1/2 分段切换 + × 关闭
    let header = div()
        .w_full()
        .px_1()
        .pb_2()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id("set-back-sub")
                        .w(px(28.))
                        .h(px(28.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xFFFF_FF18)).text_color(rgba(GTV_TEXT_PRIMARY_RGBA)))
                        .child(IconName::ChevronLeft)
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.settings_page = PlayerSettingsPage::Root;
                            this.sub_open_dropdown = None;
                            this.sub_slider_dragging = None;
                            this.reset_popover_scroll();
                            this.touch_activity();
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                        .child("字幕设置"),
                )
                .child(
                    div()
                        .p(px(2.))
                        .rounded_full()
                        .bg(rgba(0x0E10_14D8))
                        .border_1()
                        .border_color(rgba(0xFFFF_FF1E))
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .children([0u8, 1u8].into_iter().map(|slot| {
                            let selected = active_preset == slot;
                            let id_s = if slot == 0 {
                                "sub-preset-1"
                            } else {
                                "sub-preset-2"
                            };
                            let label = if slot == 0 { "1" } else { "2" };
                            let mut btn = div()
                                .id(id_s)
                                .w(px(24.))
                                .h(px(22.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .child(label);
                            if selected {
                                btn = btn
                                    .bg(rgba(0x2E33_3EFF))
                                    .text_color(rgba(GTV_TEXT_PRIMARY_RGBA));
                            } else {
                                btn = btn
                                    .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                                    .hover(|s| s.text_color(rgba(GTV_TEXT_PRIMARY_RGBA)));
                            }
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.sub_open_dropdown = None;
                                let style_opt = if let Ok(mut st) = this.shared.lock() {
                                    st.subtitle_active_preset = slot;
                                    let active = st.active_subtitle_preset().clone();
                                    st.sub_scale = active.scale_factor();
                                    st.protect_ass_effects =
                                        active.ass_override == SubAssOverride::No;
                                    st.notify_subtitle_settings_changed();
                                    st.set_toast(format!("已切换至字幕预设 {}", slot + 1));
                                    Some(active)
                                } else {
                                    None
                                };
                                if let Some(active) = style_opt {
                                    let _ = this.mpv.apply_subtitle_style(&active);
                                }
                                cx.notify();
                            }))
                        })),
                ),
        )
        .child(
            div()
                .id("sub-panel-close")
                .w(px(28.))
                .h(px(28.))
                .rounded_full()
                .bg(rgba(0x2327_30D8))
                .border_1()
                .border_color(rgba(0xFFFF_FF1E))
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0x3237_42FF)).text_color(rgba(GTV_TEXT_PRIMARY_RGBA)))
                .child(IconName::X)
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.active_popover = None;
                    this.settings_page = PlayerSettingsPage::Root;
                    this.sub_open_dropdown = None;
                    this.sub_slider_dragging = None;
                    this.touch_activity();
                    cx.notify();
                })),
        );

    // 2. 字幕字体下拉框
    let font_open = open_dropdown == Some(SubDropdownKind::Font);
    let current_font = style.font_family.clone();
    let mut font_wrap = div().relative().w_full().child(
        div()
            .id("sub-font-trigger")
            .w_full()
            .h(px(36.))
            .px_3p5()
            .rounded_full()
            .bg(rgba(0x2327_30EB))
            .border_1()
            .border_color(if font_open {
                rgba(0xF1F3_F499)
            } else {
                rgba(0xFFFF_FF20)
            })
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .cursor_pointer()
            .text_xs()
            .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
            .hover(|s| s.bg(rgba(0x2C31_3CFF)))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(current_font.clone()),
            )
            .child(
                div()
                    .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                    .child(if font_open {
                        IconName::ChevronUp
                    } else {
                        IconName::ChevronDown
                    }),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.sub_open_dropdown = if this.sub_open_dropdown == Some(SubDropdownKind::Font) {
                    None
                } else {
                    Some(SubDropdownKind::Font)
                };
                this.touch_activity();
                cx.notify();
            })),
    );
    if font_open {
        let mut menu_list = div()
            .id("sub-font-menu")
            .w(px(308.))
            .max_h(px(210.))
            .overflow_y_scroll()
            .p_1p5()
            .rounded_2xl()
            .bg(rgba(0x1B1E_26FC))
            .border_1()
            .border_color(rgba(0xFFFF_FF28))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_0p5()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation());

        for (idx, font_name) in installed_fonts.unwrap_or_default().into_iter().enumerate() {
            let selected = font_name.eq_ignore_ascii_case(&current_font);
            let chosen = font_name.clone();
            let mut item = div()
                .id(ElementId::Name(format!("sub-font-opt-{idx}").into()))
                .w_full()
                .px_3()
                .py_1p5()
                .rounded_lg()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .text_xs()
                .cursor_pointer()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(font_name),
                );
            if selected {
                item = item
                    .bg(rgba(0x3237_42FF))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                    .child(IconName::Check);
            } else {
                item = item
                    .text_color(rgba(0xE8EA_EDCC))
                    .hover(|s| s.bg(rgba(0xFFFF_FF14)).text_color(rgba(GTV_TEXT_PRIMARY_RGBA)));
            }
            menu_list = menu_list.child(item.on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.sub_open_dropdown = None;
                let _ = this.mpv.set_sub_font(&chosen);
                if let Ok(mut st) = this.shared.lock() {
                    st.active_subtitle_preset_mut().font_family = chosen.clone();
                    st.notify_subtitle_settings_changed();
                    st.touch_activity();
                    st.bump_rev();
                }
                cx.notify();
            })));
        }

        font_wrap = font_wrap.child(
            div().absolute().left_0().bottom_0().w_0().h_0().child(
                deferred(
                    anchored()
                        .anchor(Anchor::TopLeft)
                        .offset(point(px(0.), px(6.)))
                        .snap_to_window_with_margin(px(12.))
                        .child(menu_list),
                )
                .with_priority(30),
            ),
        );
    }

    let font_section = div()
        .w_full()
        .px_1p5()
        .py_1()
        .flex()
        .flex_col()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                .child("字幕字体"),
        )
        .child(font_wrap);

    // 3. 字幕同步（−  0.0s  +）
    let sync_section = div()
        .w_full()
        .px_1p5()
        .py_1()
        .flex()
        .flex_col()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                .child("字幕同步"),
        )
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id("sub-d-minus")
                        .w(px(32.))
                        .h(px(32.))
                        .rounded_full()
                        .bg(rgba(0x2327_30EB))
                        .border_1()
                        .border_color(rgba(0xFFFF_FF20))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0x3237_42FF)))
                        .child("−")
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            let next = if let Ok(mut st) = this.shared.lock() {
                                st.sub_delay_sec =
                                    ((st.sub_delay_sec - 0.1) * 10.0).round() / 10.0;
                                st.sub_delay_sec = st.sub_delay_sec.clamp(-30.0, 30.0);
                                st.touch_activity();
                                st.bump_rev();
                                st.sub_delay_sec
                            } else {
                                return;
                            };
                            let _ = this.mpv.set_sub_delay(next);
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id("sub-d-reset")
                        .flex_1()
                        .h(px(34.))
                        .px_3p5()
                        .rounded_full()
                        .bg(rgba(0x1E22_2BEB))
                        .border_1()
                        .border_color(rgba(0xFFFF_FF20))
                        .flex()
                        .items_center()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0x2C31_3CFF)))
                        .child(format!("{sub_delay_sec:.1}s"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            if let Ok(mut st) = this.shared.lock() {
                                st.sub_delay_sec = 0.0;
                                st.touch_activity();
                                st.bump_rev();
                            }
                            let _ = this.mpv.set_sub_delay(0.0);
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id("sub-d-plus")
                        .w(px(32.))
                        .h(px(32.))
                        .rounded_full()
                        .bg(rgba(0x2327_30EB))
                        .border_1()
                        .border_color(rgba(0xFFFF_FF20))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0x3237_42FF)))
                        .child("+")
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            let next = if let Ok(mut st) = this.shared.lock() {
                                st.sub_delay_sec =
                                    ((st.sub_delay_sec + 0.1) * 10.0).round() / 10.0;
                                st.sub_delay_sec = st.sub_delay_sec.clamp(-30.0, 30.0);
                                st.touch_activity();
                                st.bump_rev();
                                st.sub_delay_sec
                            } else {
                                return;
                            };
                            let _ = this.mpv.set_sub_delay(next);
                            cx.notify();
                        })),
                ),
        );

    // 4. 粗体开关
    let bold_on = style.bold;
    let bold_row = div()
        .id("sub-bold-toggle")
        .w_full()
        .px_1p5()
        .py_1p5()
        .flex()
        .items_center()
        .justify_between()
        .cursor_pointer()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                .child("粗体"),
        )
        .child(
            div()
                .relative()
                .w(px(40.))
                .h(px(22.))
                .rounded_full()
                .border_1()
                .border_color(if bold_on {
                    rgba(GTV_PILL_WHITE_RGBA)
                } else {
                    rgba(0xFFFF_FF26)
                })
                .bg(if bold_on {
                    rgba(GTV_PILL_WHITE_RGBA)
                } else {
                    rgba(0x2327_30FF)
                })
                .child(
                    div()
                        .absolute()
                        .top(px(2.))
                        .left(px(if bold_on { 20.0 } else { 2.0 }))
                        .w(px(16.))
                        .h(px(16.))
                        .rounded_full()
                        .bg(if bold_on {
                            rgba(GTV_INK_DARK_RGBA)
                        } else {
                            rgba(GTV_PILL_WHITE_RGBA)
                        }),
                ),
        )
        .on_click(cx.listener(|this, _, _, cx| {
            cx.stop_propagation();
            this.sub_open_dropdown = None;
            let next = if let Ok(mut st) = this.shared.lock() {
                let p = st.active_subtitle_preset_mut();
                p.bold = !p.bold;
                let v = p.bold;
                st.notify_subtitle_settings_changed();
                st.touch_activity();
                st.bump_rev();
                v
            } else {
                return;
            };
            let _ = this.mpv.set_sub_bold(next);
            cx.notify();
        }));

    // 5. 强制覆盖 ASS/SSA 字幕下拉框（向上展开避免被面板底部裁切，对齐参考图 3）
    let ass_open = open_dropdown == Some(SubDropdownKind::AssOverride);
    let cur_ass = style.ass_override;
    let mut ass_wrap = div().relative().w_full().child(
        div()
            .id("sub-ass-trigger")
            .w_full()
            .h(px(36.))
            .px_3p5()
            .rounded_full()
            .bg(rgba(0x2327_30EB))
            .border_1()
            .border_color(if ass_open {
                rgba(0xF1F3_F499)
            } else {
                rgba(0xFFFF_FF20)
            })
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .cursor_pointer()
            .text_xs()
            .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
            .hover(|s| s.bg(rgba(0x2C31_3CFF)))
            .child(cur_ass.display_name())
            .child(
                div()
                    .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                    .child(if ass_open {
                        IconName::ChevronUp
                    } else {
                        IconName::ChevronDown
                    }),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.sub_open_dropdown =
                    if this.sub_open_dropdown == Some(SubDropdownKind::AssOverride) {
                        None
                    } else {
                        Some(SubDropdownKind::AssOverride)
                    };
                this.touch_activity();
                cx.notify();
            })),
    );
    if ass_open {
        let mut ass_menu = div()
            .id("sub-ass-menu")
            .w(px(308.))
            .p_1p5()
            .rounded_2xl()
            .bg(rgba(0x1B1E_26FC))
            .border_1()
            .border_color(rgba(0xFFFF_FF28))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_0p5()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        for &mode in SubAssOverride::ALL {
            let selected = mode == cur_ass;
            let mut item = div()
                .id(ElementId::Name(format!("sub-ass-opt-{}", mode.mpv_value()).into()))
                .w_full()
                .px_3()
                .py_2()
                .rounded_xl()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .text_xs()
                .cursor_pointer()
                .child(mode.display_name())
                .child(
                    div()
                        .text_xs()
                        .text_color(if selected {
                            rgba(0xE8EA_EDCC)
                        } else {
                            rgba(GTV_TEXT_SECONDARY_RGBA)
                        })
                        .child(mode.description()),
                );
            if selected {
                item = item
                    .bg(rgba(0x3237_42FF))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgba(GTV_TEXT_PRIMARY_RGBA));
            } else {
                item = item
                    .text_color(rgba(0xE8EA_EDDD))
                    .hover(|s| s.bg(rgba(0xFFFF_FF14)).text_color(rgba(GTV_TEXT_PRIMARY_RGBA)));
            }
            ass_menu = ass_menu.child(item.on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.sub_open_dropdown = None;
                let _ = this.mpv.set_sub_ass_override_mode(mode);
                if let Ok(mut st) = this.shared.lock() {
                    st.active_subtitle_preset_mut().ass_override = mode;
                    st.protect_ass_effects = mode == SubAssOverride::No;
                    st.notify_subtitle_settings_changed();
                    st.touch_activity();
                    st.bump_rev();
                }
                cx.notify();
            })));
        }

        ass_wrap = ass_wrap.child(
            div().absolute().left_0().top_0().w_0().h_0().child(
                deferred(
                    anchored()
                        .anchor(Anchor::BottomLeft)
                        .offset(point(px(0.), px(-6.)))
                        .snap_to_window_with_margin(px(12.))
                        .child(ass_menu),
                )
                .with_priority(30),
            ),
        );
    }

    let ass_section = div()
        .w_full()
        .px_1p5()
        .pt_1()
        .pb_1p5()
        .flex()
        .flex_col()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                .child("强制覆盖 ASS/SSA 字幕"),
        )
        .child(ass_wrap);

    scroll_body
        .child(header)
        .child(font_section)
        .child(sync_section)
        .child(sub_slider_row(
            SubSliderKind::FontSize,
            "字幕大小",
            style.font_size.to_string(),
            style.font_size as f32,
            slider_bounds[0].clone(),
            cx,
        ))
        .child(sub_slider_row(
            SubSliderKind::Pos,
            "字幕位置",
            style.pos.to_string(),
            style.pos as f32,
            slider_bounds[1].clone(),
            cx,
        ))
        .child(sub_slider_row(
            SubSliderKind::BorderSize,
            "字幕描边",
            style.border_size.to_string(),
            style.border_size as f32,
            slider_bounds[2].clone(),
            cx,
        ))
        .child(sub_slider_row(
            SubSliderKind::ShadowOffset,
            "字幕阴影偏移",
            style.shadow_offset.to_string(),
            style.shadow_offset as f32,
            slider_bounds[3].clone(),
            cx,
        ))
        .child(sub_slider_row(
            SubSliderKind::ScalePct,
            "字幕缩放",
            style.scale_label(),
            style.scale_pct as f32,
            slider_bounds[4].clone(),
            cx,
        ))
        .child(bold_row)
        .child(ass_section)
}

/// 弹幕开关 / 偏移 / 显示区域 / 透明度与屏蔽控件组（弹幕弹窗与设置子页共用）
#[allow(clippy::too_many_arguments)]
fn append_danmaku_controls(
    scroll_body: Div,
    danmaku_enabled: bool,
    danmaku_pool_count: usize,
    danmaku_source_name: &str,
    danmaku_offset_sec: f64,
    danmaku_area_label: &str,
    danmaku_opacity_pct: u8,
    danmaku_filter_cfg: &DanmakuFilterConfig,
    cx: &mut Context<OverlayView>,
) -> Div {
    let pool_hint = if danmaku_pool_count > 0 {
        Some(format!("{danmaku_pool_count} 条"))
    } else {
        None
    };
    let source_title = if danmaku_source_name.is_empty() {
        "弹幕池：未加载"
    } else {
        danmaku_source_name
    };
    scroll_body
        .child(popover_header("高刷时间轴弹幕"))
        .child(
            popover_option(
                ElementId::Name("dm-toggle-enabled".into()),
                if danmaku_enabled {
                    "弹幕已开启"
                } else {
                    "弹幕已关闭"
                },
                pool_hint,
                danmaku_enabled,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                if let Ok(mut st) = this.shared.lock() {
                    st.danmaku.enabled = !st.danmaku.enabled;
                    st.touch_activity();
                    st.bump_rev();
                }
                cx.notify();
            })),
        )
        .child(
            popover_option(
                ElementId::Name("dm-refresh".into()),
                format!("刷新 ({source_title})"),
                Some("重拉".into()),
                false,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                if let Ok(mut st) = this.shared.lock() {
                    st.request_fetch_danmaku();
                }
                cx.notify();
            })),
        )
        .child(popover_divider())
        .child(
            div()
                .px_2()
                .py_1()
                .flex()
                .items_center()
                .justify_between()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                        .child("偏移"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(popover_chip("dm-off-m", "-1s", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                cx.stop_propagation();
                                if let Ok(mut st) = this.shared.lock() {
                                    st.danmaku.offset_sec =
                                        (st.danmaku.offset_sec - 1.0).clamp(-60.0, 60.0);
                                    st.touch_activity();
                                    st.bump_rev();
                                }
                                cx.notify();
                            },
                        )))
                        .child(
                            popover_chip(
                                "dm-off-0",
                                format!("{danmaku_offset_sec:.0}s"),
                                danmaku_offset_sec.abs() < 0.05,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                if let Ok(mut st) = this.shared.lock() {
                                    st.danmaku.offset_sec = 0.0;
                                    st.touch_activity();
                                    st.bump_rev();
                                }
                                cx.notify();
                            })),
                        )
                        .child(popover_chip("dm-off-p", "+1s", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                cx.stop_propagation();
                                if let Ok(mut st) = this.shared.lock() {
                                    st.danmaku.offset_sec =
                                        (st.danmaku.offset_sec + 1.0).clamp(-60.0, 60.0);
                                    st.touch_activity();
                                    st.bump_rev();
                                }
                                cx.notify();
                            },
                        ))),
                ),
        )
        .child(
            div()
                .px_2()
                .py_1()
                .flex()
                .items_center()
                .justify_between()
                .gap_1()
                .child(
                    popover_chip("dm-area-q", "1/4屏", danmaku_area_label == "1/4 屏").on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            if let Ok(mut st) = this.shared.lock() {
                                st.danmaku.set_area_label("1/4 屏");
                                st.touch_activity();
                                st.bump_rev();
                            }
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    popover_chip("dm-area-h", "半屏", danmaku_area_label == "半屏").on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            if let Ok(mut st) = this.shared.lock() {
                                st.danmaku.set_area_label("半屏");
                                st.touch_activity();
                                st.bump_rev();
                            }
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    popover_chip("dm-area-f", "全屏", danmaku_area_label == "全屏").on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            if let Ok(mut st) = this.shared.lock() {
                                st.danmaku.set_area_label("全屏");
                                st.touch_activity();
                                st.bump_rev();
                            }
                            cx.notify();
                        }),
                    ),
                ),
        )
        .child(
            div()
                .px_2()
                .py_1()
                .flex()
                .items_center()
                .justify_between()
                .gap_1()
                .child(
                    popover_chip("dm-op-70", "70%", danmaku_opacity_pct == 70).on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            if let Ok(mut st) = this.shared.lock() {
                                st.danmaku.opacity_pct = 70;
                                st.touch_activity();
                                st.bump_rev();
                            }
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    popover_chip("dm-op-85", "85%", danmaku_opacity_pct == 85).on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            if let Ok(mut st) = this.shared.lock() {
                                st.danmaku.opacity_pct = 85;
                                st.touch_activity();
                                st.bump_rev();
                            }
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    popover_chip("dm-op-90", "90%", danmaku_opacity_pct == 90).on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            if let Ok(mut st) = this.shared.lock() {
                                st.danmaku.opacity_pct = 90;
                                st.touch_activity();
                                st.bump_rev();
                            }
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    popover_chip("dm-op-100", "100%", danmaku_opacity_pct == 100).on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            if let Ok(mut st) = this.shared.lock() {
                                st.danmaku.opacity_pct = 100;
                                st.touch_activity();
                                st.bump_rev();
                            }
                            cx.notify();
                        }),
                    ),
                ),
        )
        .child(
            div()
                .px_2()
                .py_1()
                .flex()
                .items_center()
                .justify_between()
                .gap_1()
                .child(
                    popover_chip("dm-blk-top", "屏蔽顶", danmaku_filter_cfg.block_top).on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            if let Ok(mut st) = this.shared.lock() {
                                let mut cfg = st.danmaku.filter_config.clone();
                                cfg.block_top = !cfg.block_top;
                                st.danmaku.set_filter_config(cfg);
                                st.touch_activity();
                                st.bump_rev();
                            }
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    popover_chip("dm-blk-bot", "屏蔽底", danmaku_filter_cfg.block_bottom).on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            if let Ok(mut st) = this.shared.lock() {
                                let mut cfg = st.danmaku.filter_config.clone();
                                cfg.block_bottom = !cfg.block_bottom;
                                st.danmaku.set_filter_config(cfg);
                                st.touch_activity();
                                st.bump_rev();
                            }
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    popover_chip("dm-blk-col", "屏蔽彩", danmaku_filter_cfg.block_color).on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            if let Ok(mut st) = this.shared.lock() {
                                let mut cfg = st.danmaku.filter_config.clone();
                                cfg.block_color = !cfg.block_color;
                                st.danmaku.set_filter_config(cfg);
                                st.touch_activity();
                                st.bump_rev();
                            }
                            cx.notify();
                        }),
                    ),
                ),
        )
}

/// 顶栏右侧极简窗口控制按钮（风格与主程序一致）
fn win_ctrl_btn(id: &'static str, icon: IconName, danger: bool) -> Stateful<Div> {
    let d = div()
        .id(id)
        .w(px(34.))
        .h_full()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .text_color(rgba(0xE2E8_F0EE))
        .cursor_pointer()
        .occlude()
        .child(icon);
    if danger {
        d.hover(|s| s.bg(rgba(0xE811_23CC)))
    } else {
        d.hover(|s| s.bg(rgba(0xFFFF_FF20)))
    }
}

fn t_is_primary(tr: &MpvTrack) -> bool {
    tr.main_selection != Some(2)
}

fn popover_divider() -> Div {
    div().w_full().h(px(1.)).my_1().bg(rgba(0xFFFF_FF14))
}

fn popover_empty_hint(text: &'static str) -> Div {
    div()
        .px_3()
        .py_1p5()
        .text_xs()
        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
        .child(text)
}

fn popover_chip(
    id: &'static str,
    label: impl Into<SharedString>,
    active: bool,
) -> Stateful<Div> {
    let base = div()
        .id(id)
        .px_2p5()
        .py_1()
        .rounded_full()
        .text_xs()
        .cursor_pointer()
        .child(label.into());
    if active {
        base.bg(rgba(GTV_PILL_WHITE_RGBA))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgba(GTV_INK_DARK_RGBA))
            .hover(|s| s.bg(rgba(0xFFFF_FFFF)))
    } else {
        base.bg(rgba(0xFFFF_FF18))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
            .hover(|s| s.bg(rgba(0xFFFF_FF2E)))
    }
}

fn popover_header(title: &'static str) -> Div {
    div()
        .px_2p5()
        .pt_1()
        .pb_1p5()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
        .child(title)
}

fn popover_option(
    id: ElementId,
    label: impl Into<SharedString>,
    hint: Option<String>,
    active: bool,
) -> Stateful<Div> {
    let mut row = div()
        .id(id)
        .w_full()
        .px_3()
        .py_2()
        .rounded_xl()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .text_xs()
        .cursor_pointer();

    if active {
        row = row
            .bg(rgba(GTV_PILL_WHITE_RGBA))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgba(GTV_INK_DARK_RGBA))
            .hover(|s| s.bg(rgba(0xFFFF_FFFF)));
    } else {
        row = row
            .bg(rgba(0x0000_0000))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
            .hover(|s| s.bg(rgba(0xFFFF_FF1A)));
    }

    row = row.child(
        div()
            .min_w_0()
            .flex_1()
            .overflow_hidden()
            .whitespace_nowrap()
            .child(label.into()),
    );
    if active {
        row = row.child(div().flex_shrink_0().child(IconName::Check));
    } else if let Some(h) = hint {
        row = row.child(
            div()
                .flex_shrink_0()
                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                .child(h),
        );
    }
    row
}

/// 带柔和深色投影的右上角 OSD 文字（确保在明亮视频画面上清晰可读）
fn osd_shadow_text(text: String) -> Div {
    div()
        .relative()
        .flex()
        .items_center()
        .justify_end()
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .child(
            div()
                .absolute()
                .left(px(0.5))
                .top(px(1.0))
                .text_color(rgba(0x0000_00CC))
                .whitespace_nowrap()
                .child(text.clone()),
        )
        .child(
            div()
                .relative()
                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                .whitespace_nowrap()
                .child(text),
        )
}

/// 极简矢量旋转圆环加载指示器（无文字与外框，与主程序风格一致）
fn player_loading_ring(size_px: f32, stroke_px: f32, phase_rad: f32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let cx = f32::from(bounds.origin.x) + w * 0.5;
            let cy = f32::from(bounds.origin.y) + h * 0.5;
            let r = (w.min(h) * 0.5 - stroke_px * 0.6).max(2.0);

            let mut track = PathBuilder::stroke(px(stroke_px));
            track.move_to(point(px(cx + r), px(cy)));
            track.arc_to(
                point(px(r), px(r)),
                px(0.),
                false,
                true,
                point(px(cx - r), px(cy)),
            );
            track.arc_to(
                point(px(r), px(r)),
                px(0.),
                false,
                true,
                point(px(cx + r), px(cy)),
            );
            track.close();
            if let Ok(path) = track.build() {
                window.paint_path(path, rgba(0xFFFF_FF3C));
            }

            let start_a = -std::f32::consts::FRAC_PI_2 + phase_rad;
            let end_a = start_a + 85.0_f32.to_radians();
            let p0 = point(px(cx + r * start_a.cos()), px(cy + r * start_a.sin()));
            let p1 = point(px(cx + r * end_a.cos()), px(cy + r * end_a.sin()));
            let mut arc = PathBuilder::stroke(px(stroke_px));
            arc.move_to(p0);
            arc.arc_to(point(px(r), px(r)), px(0.), false, true, p1);
            if let Ok(path) = arc.build() {
                window.paint_path(path, rgba(0xFFFF_FFFF));
            }
        },
    )
    .w(px(size_px))
    .h(px(size_px))
}

/// 后台 tokio IPC 循环（连接到 `beaver-app`）
pub async fn run_ipc_loop(
    pipe_name: String,
    auth_token: String,
    shared: Arc<Mutex<PlayerSharedState>>,
    mpv: Arc<MpvPlayer>,
    host: HostWindowHandle,
) {
    let shader_dir = find_shader_dir();
    let mut applied_anime4k: Option<Anime4kPreset> = None;
    let (mut reader, mut writer) =
        match IpcPipeClient::connect_and_handshake(&pipe_name, &auth_token, Duration::from_secs(8))
            .await
        {
            Ok(pair) => {
                info!("已成功连接并握手主程序管道: {pipe_name}");
                pair
            }
            Err(e) => {
                warn!("连接主程序管道失败: {e}");
                return;
            }
        };

    let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel::<PlayerToApp>();
    if let Ok(mut st) = shared.lock() {
        st.ipc_event_tx = Some(ev_tx);
    }

    let mpv_ver = mpv.api_version();
    let _ = writer
        .send(&IpcEnvelope::notification(PlayerToApp::Ready {
            mpv_version: mpv_ver,
        }))
        .await;

    let mut tick_interval = tokio::time::interval(Duration::from_millis(500));

    loop {
        tokio::select! {
            Some(ev) = ev_rx.recv() => {
                let is_stopped = matches!(ev, PlayerToApp::PlaybackStopped { .. });
                if writer.send(&IpcEnvelope::notification(ev)).await.is_err() {
                    info!("主程序管道已断开，停止发送上行事件");
                    break;
                }
                if is_stopped {
                    break;
                }
            }
            _ = tick_interval.tick() => {
                let (snap, quit) = {
                    let st = shared.lock().unwrap();
                    (st.snapshot(), st.should_quit)
                };
                if writer.send(&IpcEnvelope::notification(PlayerToApp::ProgressTick(snap.clone()))).await.is_err() {
                    info!("主程序管道已断开，结束 IPC 上报循环");
                    break;
                }
                if quit {
                    let _ = writer.send(&IpcEnvelope::notification(PlayerToApp::PlaybackStopped {
                        final_position_sec: snap.position_sec,
                        reason: "normal".to_string(),
                    })).await;
                    break;
                }
            }
            recv_res = reader.recv() => {
                match recv_res {
                    Ok(env) => match env.payload {
                        AppToPlayer::HandshakeAck { .. } => {}
                        AppToPlayer::Ping => {
                            let _ = writer.send(&IpcEnvelope::notification(PlayerToApp::Pong)).await;
                        }
                        AppToPlayer::PlayLoad(payload) => {
                            info!("收到 PlayLoad: title={}, url={}", payload.title, payload.media_url);
                            host.set_title(&format!("Beaver Player - {}", payload.title));
                            {
                                let mut st = shared.lock().unwrap();
                                st.title = payload.title.clone();
                                st.media_url = payload.media_url.clone();
                                st.loading_media = true;
                                st.position_sec = payload.start_position_sec;
                                st.hdr_mode = payload.hdr_mode;
                                st.playback_quality = payload.playback_quality;
                                st.is_transcoding = payload.is_transcoding;
                                st.anime4k_preset = payload.anime4k_preset;
                                st.has_prev_episode = payload.has_prev_episode;
                                st.has_next_episode = payload.has_next_episode;
                                st.episode_hint = payload.episode_hint.clone();
                                st.episodes = payload.episodes.clone();
                                st.current_episode_index = payload.current_episode_index;
                                st.skip_segments = payload.skip_segments.clone();
                                st.skip_mode = payload.skip_mode;
                                st.auto_skipped_starts.clear();
                                st.cache_time_sec = 0.0;
                                st.cache_speed_bps = 0;
                                st.chapters = payload.chapters.clone();
                                st.routes = payload.routes.clone();
                                st.osd_auto_hide_sec = payload.osd_auto_hide_sec;
                                st.click_canvas_pause = payload.click_canvas_pause;
                                st.prevent_sleep = payload.prevent_sleep;
                                st.subtitle_active_preset = payload.subtitle_active_preset.min(1);
                                st.subtitle_presets = [
                                    payload.subtitle_presets[0].normalized(),
                                    payload.subtitle_presets[1].normalized(),
                                ];
                                let active_sub = st.active_subtitle_preset().clone();
                                st.protect_ass_effects =
                                    active_sub.ass_override == SubAssOverride::No;
                                st.sub_scale = active_sub.scale_factor();
                                st.speed = payload.default_speed.clamp(0.5, 2.5);
                                st.trickplay = payload.trickplay.clone();
                                st.show_trickplay = payload.show_trickplay;
                                st.show_chapters = payload.show_chapters;
                                st.trickplay_thumbs.clear();
                                st.trickplay_requested.clear();
                                st.preload_next_episode = payload.preload_next_episode;
                                st.preload_requested_for_session = false;
                                st.pending_audio_track = payload.preferred_audio_track;
                                st.pending_subtitle_track = payload.preferred_subtitle_track;
                                st.pending_subtitle_title = payload.preferred_subtitle_title.clone();
                                st.pending_secondary_subtitle_track =
                                    payload.preferred_secondary_subtitle_track;
                                st.pending_secondary_subtitle_title =
                                    payload.preferred_secondary_subtitle_title.clone();
                                st.pending_audio_lang = payload.preferred_audio_lang.clone();
                                st.pending_subtitle_lang = payload.preferred_subtitle_lang.clone();
                                st.pending_secondary_subtitle_lang =
                                    payload.preferred_secondary_subtitle_lang.clone();
                                st.online_subtitles.clear();
                                st.online_sub_loading = false;
                                st.online_sub_error = None;
                                st.danmaku.enabled = payload.danmaku_enabled;
                                st.danmaku.set_area_label(&payload.danmaku_area);
                                st.danmaku.opacity_pct = payload.danmaku_opacity_pct;
                                st.danmaku.set_filter_config(DanmakuFilterConfig {
                                    keywords: payload.danmaku_block_keywords.clone(),
                                    regex_patterns: payload.danmaku_block_keywords.clone(),
                                    block_top: payload.danmaku_block_top,
                                    block_bottom: payload.danmaku_block_bottom,
                                    block_color: payload.danmaku_block_color,
                                });
                                if let Some(smtc) = &st.smtc {
                                    let subtitle = payload
                                        .episode_hint
                                        .as_deref()
                                        .unwrap_or("Beaver Player");
                                    smtc.update_metadata(&payload.title, subtitle);
                                    smtc.update_playback_state(
                                        st.paused,
                                        payload.has_prev_episode,
                                        payload.has_next_episode,
                                    );
                                }
                                st.wake_lock = if payload.prevent_sleep {
                                    Some(WakeLock::acquire())
                                } else {
                                    None
                                };
                                st.set_osd_visible(true);
                            }

                            let effective_cache_dir = payload
                                .disk_cache_dir
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(std::path::PathBuf::from)
                                .unwrap_or_else(beaver_core::player_cache_dir);
                            let use_disk_cache =
                                payload.disk_cache_gb > 0 || payload.preload_next_episode;

                            {
                                let mut st = shared.lock().unwrap();
                                st.temp_disk_cache_dir =
                                    if payload.disk_cache_gb == 0 && payload.preload_next_episode {
                                        Some(effective_cache_dir.clone())
                                    } else {
                                        None
                                    };
                            }

                            // 立即应用设置页下发的 HDR / 硬解 / ASS 保护 / 字号 / 倍速 / 缩放记忆 / 兼容开关 / 缓存策略
                            if let Err(e) = mpv.set_hdr_mode(payload.hdr_mode) {
                                warn!("应用 HDR 策略失败: {e}");
                            }
                            if let Err(e) = mpv.set_hwdec(&payload.hwdec_mode) {
                                warn!("应用硬件解码模式失败: {e}");
                            }
                            let active_sub_style = payload.subtitle_presets
                                [(payload.subtitle_active_preset as usize).min(1)]
                                .normalized();
                            if let Err(e) = mpv.apply_subtitle_style(&active_sub_style) {
                                warn!("应用字幕样式预设失败: {e}");
                            }
                            if let Err(e) = mpv.set_speed(payload.default_speed) {
                                warn!("应用默认播放倍速失败: {e}");
                            }
                            if let Some(ref mode_str) = payload.initial_scale_mode {
                                let mode = VideoScaleMode::from_str_lossy(mode_str);
                                if let Err(e) = mpv.set_scale_mode(mode) {
                                    warn!("恢复缩放模式失败: {e}");
                                } else if let Ok(mut st) = shared.lock() {
                                    st.scale_mode = mode;
                                }
                            }
                            if let Err(e) = mpv.set_low_quality_decode(payload.low_quality_decode) {
                                warn!("应用低质量解码开关失败: {e}");
                            }
                            if let Err(e) = mpv.set_force_stereo(payload.force_stereo_audio) {
                                warn!("应用强制立体声失败: {e}");
                            }
                            if let Err(e) = mpv.set_stretch_image_subs(payload.stretch_image_subs) {
                                warn!("应用图形字幕拉伸失败: {e}");
                            }
                            if payload.start_fullscreen && !host.is_fullscreen() {
                                host.toggle_fullscreen();
                            }
                            if let Err(e) = mpv.apply_cache_config(
                                payload.cache_max_mb,
                                payload.cache_max_secs,
                                use_disk_cache,
                                Some(&effective_cache_dir),
                            ) {
                                warn!("应用播放缓存策略失败: {e}");
                            }

                            // 挂载初始着色器（避免空载荷与直链载荷连续到达时重复编译着色器）
                            if let Some(dir) = &shader_dir
                                && applied_anime4k != Some(payload.anime4k_preset)
                            {
                                let shaders = payload.anime4k_preset.resolve_shader_paths(dir);
                                let cnt = shaders.len();
                                if let Err(e) = mpv.set_shaders(&shaders) {
                                    warn!("应用初始着色器失败: {e}");
                                } else {
                                    applied_anime4k = Some(payload.anime4k_preset);
                                    if let Ok(mut st) = shared.lock() {
                                        st.active_shader_count = cnt;
                                        st.bump_rev();
                                    }
                                }
                            }

                            if let Err(e) = mpv.set_http_proxy(payload.http_proxy.as_deref()) {
                                warn!("应用 HTTP 代理设置失败: {e}");
                            }

                            if payload.media_url.trim().is_empty() {
                                // 先行开窗的空直链载荷：保持居中加载圆环旋转，等待直链解析回填
                                continue;
                            }
                            if let Err(e) = mpv.load_file(
                                &payload.media_url,
                                payload.start_position_sec,
                                &payload.http_headers,
                            ) {
                                warn!("libmpv load_file 失败: {e}");
                                if let Ok(mut st) = shared.lock() {
                                    st.loading_media = false;
                                    st.set_toast(format!("加载视频失败: {e}"));
                                    st.bump_rev();
                                }
                                let _ = writer
                                    .send(&IpcEnvelope::notification(PlayerToApp::PlayerError {
                                        code: "LOAD_FAILED".into(),
                                        message: e.to_string(),
                                    }))
                                    .await;
                            } else if !payload.external_subtitles.is_empty() {
                                for sub in &payload.external_subtitles {
                                    if let Err(e) = mpv.add_external_subtitle(
                                        &sub.url,
                                        Some(&sub.title),
                                        &sub.http_headers,
                                    ) {
                                        warn!("挂载外挂字幕「{}」失败: {e}", sub.title);
                                    } else {
                                        info!("已挂载外挂字幕: {}", sub.title);
                                    }
                                }
                            }
                        }
                        AppToPlayer::TrickplayThumbReady { thumb_index, path } => {
                            if let Ok(mut st) = shared.lock() {
                                st.trickplay_thumbs
                                    .insert(thumb_index, PathBuf::from(path));
                                st.bump_rev();
                            }
                        }
                        AppToPlayer::OnlineSubtitlesResult { items, error } => {
                            if let Ok(mut st) = shared.lock() {
                                st.online_sub_loading = false;
                                st.online_sub_error = error;
                                st.online_subtitles = items;
                                st.bump_rev();
                            }
                        }
                        AppToPlayer::AddExternalSubtitle {
                            path_or_url,
                            title,
                            http_headers,
                        } => {
                            match mpv.add_external_subtitle(
                                &path_or_url,
                                Some(&title),
                                &http_headers,
                            ) {
                                Ok(()) => {
                                    let tracks = mpv.get_tracks().unwrap_or_default();
                                    if let Ok(mut st) = shared.lock() {
                                        st.tracks = tracks;
                                        st.set_toast(format!("已热加载字幕: {title}"));
                                    }
                                }
                                Err(e) => {
                                    warn!("热加载字幕失败: {e}");
                                    if let Ok(mut st) = shared.lock() {
                                        st.set_toast(format!("热加载字幕失败: {e}"));
                                    }
                                }
                            }
                        }
                        AppToPlayer::DanmakuLoaded {
                            source_name,
                            comments_json,
                            error,
                        } => {
                            if let Some(err) = error {
                                if let Ok(mut st) = shared.lock() {
                                    st.set_toast(format!("弹幕加载失败: {err}"));
                                }
                            } else if let Ok(comments) =
                                serde_json::from_str::<Vec<DanmakuComment>>(&comments_json)
                            {
                                let count = comments.len();
                                if let Ok(mut st) = shared.lock() {
                                    let dur = st.duration_sec.max(1440.0);
                                    st.danmaku.load_pool(&source_name, comments, dur);
                                    if count > 0 {
                                        st.set_toast(format!(
                                            "已加载弹幕 ({count} 条 · {source_name})"
                                        ));
                                    }
                                    st.bump_rev();
                                }
                            }
                        }
                        AppToPlayer::Control(cmd) => {
                            let is_shutdown = matches!(cmd, PlayerControlCommand::Shutdown);
                            apply_control_command(cmd, &shared, &mpv, &host, shader_dir.as_ref());
                            if is_shutdown {
                                let pos = shared.lock().unwrap().position_sec;
                                let _ = writer.send(&IpcEnvelope::notification(PlayerToApp::PlaybackStopped {
                                    final_position_sec: pos,
                                    reason: "shutdown_cmd".to_string(),
                                })).await;
                                break;
                            }
                        }
                    },
                    Err(e) => {
                        info!("IPC 接收结束: {e}");
                        break;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{compute_next_volume, format_cache_speed};

    #[test]
    fn formats_cache_speed_units() {
        assert_eq!(format_cache_speed(0), "0 KB/s");
        assert_eq!(format_cache_speed(512), "512 B/s");
        assert_eq!(format_cache_speed(1536), "1.5 KB/s");
        assert_eq!(format_cache_speed(256 * 1024), "256 KB/s");
        assert_eq!(format_cache_speed((8.8 * 1_048_576.0) as u64), "8.8 MB/s");
    }

    #[test]
    fn volume_snaps_at_100_and_boosts_to_200() {
        assert_eq!(compute_next_volume(50.0, 5.0), 55.0);
        // 向上跨越 100% 时先吸附到 100%
        assert_eq!(compute_next_volume(97.0, 5.0), 100.0);
        // 已在 100% 时继续上滚可增益至 200%
        assert_eq!(compute_next_volume(100.0, 5.0), 105.0);
        assert_eq!(compute_next_volume(198.0, 5.0), 200.0);
        assert_eq!(compute_next_volume(200.0, 10.0), 200.0);
        // 向下跨越 100% 时先吸附到 100%
        assert_eq!(compute_next_volume(103.0, -5.0), 100.0);
        assert_eq!(compute_next_volume(100.0, -5.0), 95.0);
        assert_eq!(compute_next_volume(2.0, -5.0), 0.0);
    }
}
