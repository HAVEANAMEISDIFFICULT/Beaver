//! Beaver 核心领域模型与共享配置定义。

pub mod config;
pub mod media;
pub mod paths;
pub mod server;
pub mod session;

pub use config::{
    Anime4kPreset, AppPlaybackPrefs, AppSettings, CastAvatarStyle, DetailTitleStyle,
    EpisodeBackdropStyle, HdrMode, RequestIdentity, SeriesClickAction, ServerExtraPrefs,
    ServerListMode, ServerListSort, SkipMarkerMode, SubAssOverride, SubtitleStylePreset,
    VideoBackend, VideoOutputDriver, match_language_code, match_preferred_version,
    parse_default_speed, subtitle_font_scale,
};
pub use media::{
    ChapterInfo, CrossServerSource, ExternalLinkInfo, ExternalSubtitleTrack, FavoriteSortBy,
    GalleryImageInfo, ItemQuery, ItemSortBy, MediaDetail, MediaItem, MediaKind, MediaLibrary,
    MediaSourceInfo, MediaStreamInfo, OnlineSubtitleItem, PagedResult, PersonInfo, PlaybackInfo,
    PlaybackQuality, PlaybackResolveOptions, ProgressReport, SeasonInfo, SeriesTree, SkipSegment,
    SkipSegmentKind, TrickplayInfo, compare_favorite_items,
};
pub use paths::{
    app_data_dir, backup_dir, crashes_dir, data_cache_dir, db_path, image_cache_dir,
    install_panic_hook, legacy_localappdata_dir, logs_dir, mpv_conf_path, mpv_config_dir,
    mpv_input_conf_path, mpv_logs_dir, player_cache_dir, screenshots_dir, scripts_dir,
    subtitles_cache_dir,
};
pub use server::{AuthSession, ProviderKind, ProxyMode, ServerConfig, ServerCredentials, ServerRoute};
pub use session::{
    PlayEpisodeSummary, PlayRouteOption, PlaySessionPayload, PlaybackStateSnapshot,
};

/// Beaver 应用统一标识常量
pub const APP_NAME: &str = "Beaver";
pub const URL_SCHEME: &str = "beaver";
pub const IPC_API_VERSION: u32 = 1;
