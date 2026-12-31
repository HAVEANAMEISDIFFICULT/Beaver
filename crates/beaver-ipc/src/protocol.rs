use beaver_core::{
    Anime4kPreset, OnlineSubtitleItem, PlaySessionPayload, PlaybackQuality, PlaybackStateSnapshot,
    SubtitleStylePreset,
};
use serde::{Deserialize, Serialize};

/// JSON-RPC 2.0 统一信封
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IpcEnvelope<T> {
    pub jsonrpc: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    pub payload: T,
}

impl<T> IpcEnvelope<T> {
    pub fn notification(payload: T) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id: None,
            payload,
        }
    }

    pub fn request(id: u64, payload: T) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id: Some(id),
            payload,
        }
    }
}

/// 主程序下发给播放器的控制指令
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", content = "args", rename_all = "snake_case")]
pub enum PlayerControlCommand {
    TogglePause,
    SetPaused(bool),
    SeekRelative(f64),
    SeekAbsolute(f64),
    SetSpeed(f64),
    SetAnime4k(Anime4kPreset),
    ToggleOsd,
    ToggleFullscreen,
    Shutdown,
}

/// 主程序 → 独立播放器消息
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum AppToPlayer {
    HandshakeAck {
        server_version: u32,
    },
    PlayLoad(PlaySessionPayload),
    Control(PlayerControlCommand),
    OnlineSubtitlesResult {
        items: Vec<OnlineSubtitleItem>,
        error: Option<String>,
    },
    AddExternalSubtitle {
        path_or_url: String,
        title: String,
        http_headers: Vec<(String, String)>,
    },
    DanmakuLoaded {
        source_name: String,
        comments_json: String,
        error: Option<String>,
    },
    TrickplayThumbReady {
        thumb_index: u32,
        path: String,
    },
    Ping,
}

/// 独立播放器 → 主程序消息
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum PlayerToApp {
    Handshake {
        auth_token: String,
        pid: u32,
        api_version: u32,
    },
    Ready {
        mpv_version: u64,
    },
    ProgressTick(PlaybackStateSnapshot),
    PlayerError {
        code: String,
        message: String,
    },
    PlaybackStopped {
        final_position_sec: f64,
        reason: String,
    },
    /// 请求主程序在当前播放器窗口无缝切换上一集 / 下一集 / 指定集数或热切线路
    RequestPrevEpisode,
    RequestNextEpisode,
    RequestEpisodeIndex(usize),
    RequestSwitchRoute {
        route_id: String,
        resume_position_sec: f64,
    },
    RequestSwitchQuality {
        quality: PlaybackQuality,
        resume_position_sec: f64,
    },
    /// M2.2 下一集智能预加载、在线字幕搜索/下载与弹幕拉取
    RequestPreloadNext,
    SearchOnlineSubtitles {
        query: String,
        lang: String,
    },
    DownloadOnlineSubtitle(OnlineSubtitleItem),
    FetchDanmaku {
        keyword: String,
        episode_num: Option<u32>,
    },
    ScaleModeChanged(String),
    SubtitleSettingsChanged {
        active_preset: u8,
        presets: [SubtitleStylePreset; 2],
    },
    RequestTrickplayThumb {
        thumb_index: u32,
    },
    Pong,
}
