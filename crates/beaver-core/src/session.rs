use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::config::{
    Anime4kPreset, HdrMode, SkipMarkerMode, SubtitleStylePreset, VideoBackend, VideoOutputDriver,
};
use crate::media::{
    ChapterInfo, ExternalSubtitleTrack, PlaybackQuality, SkipSegment, TrickplayInfo,
};

/// 播放器内选集抽屉使用的轻量剧集摘要
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayEpisodeSummary {
    pub item_id: String,
    pub title: String,
    #[serde(default)]
    pub episode_code: Option<String>,
    #[serde(default)]
    pub duration_sec: f64,
    #[serde(default)]
    pub played: bool,
}

/// 播放器内线路热切抽屉使用的线路摘要
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayRouteOption {
    pub route_id: String,
    pub label: String,
    #[serde(default)]
    pub latency_ms: Option<u32>,
    #[serde(default)]
    pub is_active: bool,
}

/// 主程序下发给独立播放器的播放会话载荷
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaySessionPayload {
    pub session_id: String,
    pub title: String,
    /// 支持本地文件路径或 HTTP/HTTPS 流地址
    pub media_url: String,
    /// 可选自定义请求头（例如 Emby/Jellyfin/飞牛 Token 与 User-Agent）
    #[serde(default)]
    pub http_headers: Vec<(String, String)>,
    #[serde(default)]
    pub start_position_sec: f64,
    #[serde(default)]
    pub hdr_mode: HdrMode,
    #[serde(default)]
    pub playback_quality: PlaybackQuality,
    #[serde(default)]
    pub is_transcoding: bool,
    #[serde(default)]
    pub video_backend: VideoBackend,
    #[serde(default)]
    pub anime4k_preset: Anime4kPreset,
    #[serde(default)]
    pub disk_cache_dir: Option<String>,
    /// M1 关联元数据（用于播放进度回写 SQLite 与服务端）
    #[serde(default)]
    pub server_id: Option<String>,
    #[serde(default)]
    pub item_id: Option<String>,
    #[serde(default)]
    pub media_source_id: Option<String>,
    /// 外挂字幕列表（支持飞牛等场景的独立 HTTP Headers）
    #[serde(default)]
    pub external_subtitles: Vec<ExternalSubtitleTrack>,
    /// 是否存在上一集 / 下一集，以及可选集数提示（如 `"第 3 / 6 集"`）
    #[serde(default)]
    pub has_prev_episode: bool,
    #[serde(default)]
    pub has_next_episode: bool,
    #[serde(default)]
    pub episode_hint: Option<String>,
    /// M2.1 选集抽屉摘要列表与当前索引
    #[serde(default)]
    pub episodes: Vec<PlayEpisodeSummary>,
    #[serde(default)]
    pub current_episode_index: usize,
    /// M2.1 跳过片头/片尾区间
    #[serde(default)]
    pub skip_segments: Vec<SkipSegment>,
    /// M2.1 可热切播放线路列表
    #[serde(default)]
    pub routes: Vec<PlayRouteOption>,
    /// M2.1 来自设置页的播放器偏好
    #[serde(default = "default_osd_auto_hide_sec")]
    pub osd_auto_hide_sec: u8,
    #[serde(default = "default_true")]
    pub click_canvas_pause: bool,
    #[serde(default = "default_true")]
    pub prevent_sleep: bool,
    #[serde(default = "default_hwdec_mode")]
    pub hwdec_mode: String,
    #[serde(default = "default_true")]
    pub protect_ass_effects: bool,
    #[serde(default = "default_disk_cache_mb")]
    pub disk_cache_mb: u64,
    #[serde(default = "default_cache_max_mb")]
    pub cache_max_mb: u64,
    #[serde(default = "default_cache_max_secs")]
    pub cache_max_secs: u64,
    #[serde(default)]
    pub disk_cache_gb: u64,
    /// M2.2 弹幕配置、下一集预加载与 Trickplay 元数据
    #[serde(default = "default_true")]
    pub danmaku_enabled: bool,
    #[serde(default = "default_danmaku_area")]
    pub danmaku_area: String,
    #[serde(default = "default_danmaku_opacity_pct")]
    pub danmaku_opacity_pct: u8,
    #[serde(default)]
    pub danmaku_block_top: bool,
    #[serde(default)]
    pub danmaku_block_bottom: bool,
    #[serde(default)]
    pub danmaku_block_color: bool,
    #[serde(default)]
    pub danmaku_block_keywords: Vec<String>,
    #[serde(default)]
    pub custom_danmu_api_url: Option<String>,
    #[serde(default = "default_true")]
    pub preload_next_episode: bool,
    #[serde(default)]
    pub trickplay: Option<TrickplayInfo>,
    /// 按服务器代理策略解析出的 HTTP/SOCKS 代理地址（供 `libmpv` 使用）
    #[serde(default)]
    pub http_proxy: Option<String>,
    /// 详情页预选音轨序号（1-based，对应 mpv aid 顺序）
    #[serde(default)]
    pub preferred_audio_track: Option<i64>,
    /// 详情页预选字幕轨序号（Some(0) = 关闭字幕；Some(n) = 1-based 字幕顺序）
    #[serde(default)]
    pub preferred_subtitle_track: Option<i64>,
    /// 详情页预选外挂字幕标题（用于在挂载外挂字幕后精确匹配对应 sid）
    #[serde(default)]
    pub preferred_subtitle_title: Option<String>,
    /// 影片章节节点列表（服务端章节兜底；播放器加载后优先合并 libmpv 内封章节）
    #[serde(default)]
    pub chapters: Vec<ChapterInfo>,
    /// 视频输出驱动（`gpu-next` / `gpu`）
    #[serde(default)]
    pub vo_driver: VideoOutputDriver,
    /// 指定 D3D11 渲染 GPU 适配器名称（`None` 表示自动）
    #[serde(default)]
    pub d3d11_adapter: Option<String>,
    /// 启动播放器时是否默认全屏
    #[serde(default)]
    pub start_fullscreen: bool,
    /// 默认播放倍速
    #[serde(default = "default_one_f64")]
    pub default_speed: f64,
    /// 默认字幕缩放倍率（映射自「默认字幕字号」）
    #[serde(default = "default_one_f64")]
    pub subtitle_scale: f64,
    /// 两套字幕样式预设槽位与当前激活槽位（0 / 1）
    #[serde(default)]
    pub subtitle_active_preset: u8,
    #[serde(default)]
    pub subtitle_presets: [SubtitleStylePreset; 2],
    /// 详情页预选次字幕序号（1-based 内封字幕顺序）
    #[serde(default)]
    pub preferred_secondary_subtitle_track: Option<i64>,
    /// 详情页预选外挂次字幕标题
    #[serde(default)]
    pub preferred_secondary_subtitle_title: Option<String>,
    /// 首选音频/主字幕/次字幕语言偏好（兜底匹配）
    #[serde(default)]
    pub preferred_audio_lang: Option<String>,
    #[serde(default)]
    pub preferred_subtitle_lang: Option<String>,
    #[serde(default)]
    pub preferred_secondary_subtitle_lang: Option<String>,
    /// 片头/片尾跳过策略（关闭 / 手动按钮 / 自动跳过）
    #[serde(default)]
    pub skip_mode: SkipMarkerMode,
    /// 是否显示进度条缩略图预览
    #[serde(default = "default_true")]
    pub show_trickplay: bool,
    /// 是否在进度条上显示章节标记刻度
    #[serde(default = "default_true")]
    pub show_chapters: bool,
    /// 记忆缩放模式（若启用则传入上次保存的模式标识）
    #[serde(default)]
    pub initial_scale_mode: Option<String>,
    /// 兼容与高级渲染选项
    #[serde(default)]
    pub low_quality_decode: bool,
    #[serde(default)]
    pub force_stereo_audio: bool,
    #[serde(default)]
    pub stretch_image_subs: bool,
    /// 自定义配置文件与播放器日志路径
    #[serde(default)]
    pub mpv_conf_path: Option<String>,
    #[serde(default)]
    pub mpv_input_conf_path: Option<String>,
    #[serde(default)]
    pub mpv_log_path: Option<String>,
}

fn default_one_f64() -> f64 {
    1.0
}

fn default_danmaku_area() -> String {
    "半屏".to_string()
}

fn default_danmaku_opacity_pct() -> u8 {
    90
}

fn default_osd_auto_hide_sec() -> u8 {
    3
}

fn default_true() -> bool {
    true
}

fn default_hwdec_mode() -> String {
    "auto-safe".to_string()
}

fn default_disk_cache_mb() -> u64 {
    1024
}

fn default_cache_max_mb() -> u64 {
    650
}

fn default_cache_max_secs() -> u64 {
    600
}

impl PlaySessionPayload {
    pub fn new(title: impl Into<String>, media_url: impl Into<String>) -> Self {
        Self {
            session_id: Uuid::new_v4().to_string(),
            title: title.into(),
            media_url: media_url.into(),
            http_headers: Vec::new(),
            start_position_sec: 0.0,
            hdr_mode: HdrMode::AutoPassthrough,
            playback_quality: PlaybackQuality::Original,
            is_transcoding: false,
            video_backend: VideoBackend::D3d11,
            anime4k_preset: Anime4kPreset::Off,
            disk_cache_dir: None,
            server_id: None,
            item_id: None,
            media_source_id: None,
            external_subtitles: Vec::new(),
            has_prev_episode: false,
            has_next_episode: false,
            episode_hint: None,
            episodes: Vec::new(),
            current_episode_index: 0,
            skip_segments: Vec::new(),
            routes: Vec::new(),
            osd_auto_hide_sec: default_osd_auto_hide_sec(),
            click_canvas_pause: true,
            prevent_sleep: true,
            hwdec_mode: default_hwdec_mode(),
            protect_ass_effects: true,
            disk_cache_mb: default_disk_cache_mb(),
            cache_max_mb: default_cache_max_mb(),
            cache_max_secs: default_cache_max_secs(),
            disk_cache_gb: 0,
            danmaku_enabled: true,
            danmaku_area: default_danmaku_area(),
            danmaku_opacity_pct: default_danmaku_opacity_pct(),
            danmaku_block_top: false,
            danmaku_block_bottom: false,
            danmaku_block_color: false,
            danmaku_block_keywords: Vec::new(),
            custom_danmu_api_url: None,
            preload_next_episode: true,
            trickplay: None,
            http_proxy: None,
            preferred_audio_track: None,
            preferred_subtitle_track: None,
            preferred_subtitle_title: None,
            chapters: Vec::new(),
            vo_driver: VideoOutputDriver::default(),
            d3d11_adapter: None,
            start_fullscreen: false,
            default_speed: 1.0,
            subtitle_scale: 1.0,
            subtitle_active_preset: 0,
            subtitle_presets: [SubtitleStylePreset::default(), SubtitleStylePreset::default()],
            preferred_secondary_subtitle_track: None,
            preferred_secondary_subtitle_title: None,
            preferred_audio_lang: None,
            preferred_subtitle_lang: None,
            preferred_secondary_subtitle_lang: None,
            skip_mode: SkipMarkerMode::Manual,
            show_trickplay: true,
            show_chapters: true,
            initial_scale_mode: None,
            low_quality_decode: false,
            force_stereo_audio: false,
            stretch_image_subs: false,
            mpv_conf_path: None,
            mpv_input_conf_path: None,
            mpv_log_path: None,
        }
    }
}

/// 播放器实时状态快照（经 IPC 节流上报主程序）
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PlaybackStateSnapshot {
    pub position_sec: f64,
    pub duration_sec: f64,
    pub paused: bool,
    pub speed: f64,
    pub buffering: bool,
    pub fullscreen: bool,
    pub osd_visible: bool,
    pub fps: f32,
    pub active_shader_count: usize,
    pub danmaku_count: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::SkipSegmentKind;

    #[test]
    fn play_session_payload_roundtrip_json() {
        let mut payload = PlaySessionPayload::new("测试4K HDR样片", r"D:\Videos\demo.mkv");
        payload
            .http_headers
            .push(("User-Agent".into(), "Beaver/0.1".into()));
        payload.start_position_sec = 123.5;
        payload.hdr_mode = HdrMode::AutoPassthrough;
        payload.video_backend = VideoBackend::Vulkan;
        payload.anime4k_preset = Anime4kPreset::ModeAHq;
        payload.episodes.push(PlayEpisodeSummary {
            item_id: "ep1".into(),
            title: "第一集".into(),
            episode_code: Some("S1E1".into()),
            duration_sec: 1440.0,
            played: true,
        });
        payload.current_episode_index = 0;
        payload.skip_segments.push(SkipSegment {
            kind: SkipSegmentKind::Intro,
            start_sec: 5.0,
            end_sec: 90.0,
        });
        payload.routes.push(PlayRouteOption {
            route_id: "r1".into(),
            label: "主线路".into(),
            latency_ms: Some(32),
            is_active: true,
        });
        payload.osd_auto_hide_sec = 5;
        payload.click_canvas_pause = false;
        payload.prevent_sleep = false;
        payload.hwdec_mode = "d3d11va".into();
        payload.protect_ass_effects = false;
        payload.disk_cache_mb = 2048;
        payload.cache_max_mb = 800;
        payload.cache_max_secs = 420;
        payload.disk_cache_gb = 2;
        payload.danmaku_enabled = true;
        payload.danmaku_area = "1/4 屏".into();
        payload.danmaku_opacity_pct = 85;
        payload.danmaku_block_top = true;
        payload.danmaku_block_bottom = false;
        payload.danmaku_block_color = true;
        payload.danmaku_block_keywords = vec!["剧透".into()];
        payload.custom_danmu_api_url = Some("https://danmu.example.com".into());
        payload.preload_next_episode = false;
        payload.trickplay = Some(TrickplayInfo {
            width: 320,
            height: 180,
            tile_width: 10,
            tile_height: 10,
            interval_ms: 10_000,
            thumbnail_count: 144,
            tile_url_template: "https://jf.example.com/Videos/1/Trickplay/320/{index}.jpg".into(),
        });

        let json = serde_json::to_string(&payload).expect("serialize failed");
        let restored: PlaySessionPayload = serde_json::from_str(&json).expect("deserialize failed");
        assert_eq!(payload, restored);
    }

    #[test]
    fn snapshot_roundtrip_json() {
        let snap = PlaybackStateSnapshot {
            position_sec: 42.25,
            duration_sec: 1200.0,
            paused: false,
            speed: 1.5,
            buffering: false,
            fullscreen: true,
            osd_visible: true,
            fps: 143.8,
            active_shader_count: 6,
            danmaku_count: 500,
        };
        let json = serde_json::to_string(&snap).expect("serialize failed");
        let restored: PlaybackStateSnapshot =
            serde_json::from_str(&json).expect("deserialize failed");
        assert_eq!(snap, restored);
    }
}
