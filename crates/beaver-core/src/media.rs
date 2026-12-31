use serde::{Deserialize, Serialize};

use crate::server::ProviderKind;

/// 媒体条目类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    #[default]
    Movie,
    Series,
    Season,
    Episode,
    Video,
    Channel,
    BoxSet,
    Person,
    Unknown,
}

impl MediaKind {
    /// 搜索页筛选栏展示顺序与类型列表
    pub const SEARCH_FILTER_KINDS: &'static [MediaKind] = &[
        Self::Movie,
        Self::Series,
        Self::Episode,
        Self::Video,
        Self::Channel,
        Self::BoxSet,
        Self::Person,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Movie => "电影",
            Self::Series => "剧集",
            Self::Season => "季",
            Self::Episode => "单集",
            Self::Video => "视频",
            Self::Channel => "频道",
            Self::BoxSet => "合集",
            Self::Person => "演职人员",
            Self::Unknown => "其他",
        }
    }

    /// 搜索页筛选芯片上的简短标签
    pub fn search_filter_label(self) -> &'static str {
        match self {
            Self::Movie => "电影",
            Self::Series => "剧",
            Self::Episode => "集",
            Self::Video => "视频",
            Self::Channel => "频道",
            Self::BoxSet => "合集",
            Self::Person => "演职人员",
            _ => self.display_name(),
        }
    }
}

/// 媒体库信息
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaLibrary {
    pub id: String,
    pub server_id: String,
    pub name: String,
    #[serde(default)]
    pub collection_type: String,
    #[serde(default)]
    pub poster_url: Option<String>,
}

/// 跨服同片聚合来源标记
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrossServerSource {
    pub server_id: String,
    pub server_name: String,
    pub provider_kind: ProviderKind,
    pub item_id: String,
    #[serde(default)]
    pub resolution_tag: Option<String>,
}

/// 统一媒体卡片模型（电影 / 电视剧 / 剧集）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaItem {
    pub id: String,
    pub server_id: String,
    #[serde(default)]
    pub server_name: String,
    #[serde(default)]
    pub provider_kind: ProviderKind,
    pub title: String,
    #[serde(default)]
    pub original_title: Option<String>,
    #[serde(default)]
    pub kind: MediaKind,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub community_rating: Option<f32>,
    #[serde(default)]
    pub overview: String,
    #[serde(default)]
    pub poster_url: Option<String>,
    #[serde(default)]
    pub backdrop_url: Option<String>,
    /// 单集专属 16:9 剧照截图（Emby/Jellyfin 单集 Primary/Thumb，不继承整剧竖版海报）
    #[serde(default)]
    pub still_url: Option<String>,
    /// 透明艺术 Logo 图（优先显示在通顶 Hero 左下角）
    #[serde(default)]
    pub logo_url: Option<String>,
    /// 内容分级标签（例如 "TV-PG"、"PG-13"、"R"）
    #[serde(default)]
    pub official_rating: Option<String>,
    /// 类型分类（例如 ["动画", "剧情"]）
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub tmdb_id: Option<String>,
    #[serde(default)]
    pub imdb_id: Option<String>,
    #[serde(default)]
    pub position_sec: f64,
    #[serde(default)]
    pub duration_sec: f64,
    #[serde(default)]
    pub played: bool,
    #[serde(default)]
    pub favorite: bool,
    /// 例如 "4K DV"、"4K HDR"、"4K"、"1080P"
    #[serde(default)]
    pub resolution_tag: Option<String>,
    #[serde(default)]
    pub series_id: Option<String>,
    #[serde(default)]
    pub series_name: Option<String>,
    #[serde(default)]
    pub season_number: Option<i32>,
    #[serde(default)]
    pub episode_number: Option<i32>,
    #[serde(default)]
    pub extra_sources: Vec<CrossServerSource>,
}

impl MediaItem {
    /// 播放进度比例 `[0.0, 1.0]`
    pub fn progress_ratio(&self) -> f32 {
        if self.duration_sec > 1.0 && self.position_sec > 0.0 {
            (self.position_sec / self.duration_sec).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }

    /// 剧集角标，例如 `S01E05`
    pub fn episode_code(&self) -> Option<String> {
        match (self.season_number, self.episode_number) {
            (Some(s), Some(e)) => Some(format!("S{s:02}E{e:02}")),
            (None, Some(e)) => Some(format!("E{e:02}")),
            _ => None,
        }
    }

    /// 返回单集专属 16:9 剧照 URL（优先 `still_url`，兼容旧缓存中指向本集自身路径的 `poster_url`）
    pub fn episode_still_url(&self) -> Option<&str> {
        self.still_url.as_deref().or_else(|| {
            self.poster_url
                .as_deref()
                .filter(|u| u.contains(&format!("/Items/{}/Images/", self.id)))
        })
    }
}

/// 演职员信息
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonInfo {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub avatar_url: Option<String>,
}

/// 外部资料站链接（如 IMDb / TheMovieDb / Trakt）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalLinkInfo {
    pub name: String,
    pub url: String,
}

/// 详情页相册图片条目
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GalleryImageInfo {
    pub url: String,
    /// true = 16:9 横版剧照/背景图；false = 2:3 竖版海报
    #[serde(default)]
    pub is_landscape: bool,
    #[serde(default)]
    pub label: String,
}

/// 音视频/字幕流元数据
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaStreamInfo {
    pub index: i32,
    pub kind: String,
    #[serde(default)]
    pub codec: String,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub display_language: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub display_title: String,
    #[serde(default)]
    pub is_external: bool,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub bitrate: Option<u64>,
    #[serde(default)]
    pub video_range: Option<String>,
    #[serde(default)]
    pub bit_depth: Option<u32>,
    #[serde(default)]
    pub pixel_format: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub aspect_ratio: Option<String>,
    #[serde(default)]
    pub frame_rate: Option<f32>,
    #[serde(default)]
    pub channels: Option<u32>,
    #[serde(default)]
    pub sample_rate: Option<u32>,
}

/// 媒体源（支持多版本，如 4K HDR / 1080P / STRM 直链）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaSourceInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub container: String,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub bitrate: Option<u64>,
    #[serde(default)]
    pub is_remote_strm: bool,
    #[serde(default)]
    pub direct_stream_url: Option<String>,
    #[serde(default)]
    pub streams: Vec<MediaStreamInfo>,
}

/// 章节信息
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChapterInfo {
    pub name: String,
    pub start_sec: f64,
    #[serde(default)]
    pub image_url: Option<String>,
}

/// 影视详情页模型
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaDetail {
    pub item: MediaItem,
    #[serde(default)]
    pub tagline: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub studios: Vec<String>,
    #[serde(default)]
    pub people: Vec<PersonInfo>,
    #[serde(default)]
    pub media_sources: Vec<MediaSourceInfo>,
    #[serde(default)]
    pub chapters: Vec<ChapterInfo>,
    #[serde(default)]
    pub date_created: Option<String>,
    #[serde(default)]
    pub gallery_images: Vec<GalleryImageInfo>,
    #[serde(default)]
    pub external_links: Vec<ExternalLinkInfo>,
}

/// 剧集季信息
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeasonInfo {
    pub id: String,
    pub name: String,
    pub season_number: i32,
    #[serde(default)]
    pub episode_count: usize,
}

/// 剧集完整季/集树
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SeriesTree {
    pub seasons: Vec<SeasonInfo>,
    pub episodes_by_season: Vec<(i32, Vec<MediaItem>)>,
}

/// 外挂字幕轨道（每条字幕独立携带 HTTP Headers，原生支持飞牛影视独立鉴权域）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalSubtitleTrack {
    pub title: String,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub codec: String,
    pub url: String,
    #[serde(default)]
    pub http_headers: Vec<(String, String)>,
}

/// 播放画质与服务端转码策略
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackQuality {
    #[default]
    #[serde(alias = "transcode40_m")]
    Original,
    Transcode20M,
    Transcode10M,
    Transcode4M,
    Transcode2M,
}

impl PlaybackQuality {
    pub const ALL: &'static [Self] = &[
        Self::Original,
        Self::Transcode20M,
        Self::Transcode10M,
        Self::Transcode4M,
        Self::Transcode2M,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Original => "原画（直连）",
            Self::Transcode20M => "1080p · 20 Mbps",
            Self::Transcode10M => "1080p · 10 Mbps",
            Self::Transcode4M => "1080p · 4 Mbps",
            Self::Transcode2M => "720p · 2 Mbps",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Original => "无损原画直连播放",
            Self::Transcode20M => "服务端转码 · 蓝光画质",
            Self::Transcode10M => "服务端转码 · 均衡清晰",
            Self::Transcode4M => "服务端转码 · 省流流畅",
            Self::Transcode2M => "服务端转码 · 弱网优先",
        }
    }

    pub fn max_bitrate(self) -> Option<u64> {
        match self {
            Self::Original => None,
            Self::Transcode20M => Some(20_000_000),
            Self::Transcode10M => Some(10_000_000),
            Self::Transcode4M => Some(4_000_000),
            Self::Transcode2M => Some(2_000_000),
        }
    }

    pub fn max_height(self) -> Option<u32> {
        match self {
            Self::Original => None,
            Self::Transcode20M | Self::Transcode10M | Self::Transcode4M => Some(1080),
            Self::Transcode2M => Some(720),
        }
    }
}

/// 播放地址解析选项（控制 STRM 直连、跨域剥离令牌与服务端转码画质）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaybackResolveOptions {
    pub strm_direct_play: bool,
    pub strip_cross_origin_token: bool,
    pub quality: PlaybackQuality,
}

impl Default for PlaybackResolveOptions {
    fn default() -> Self {
        Self {
            strm_direct_play: true,
            strip_cross_origin_token: true,
            quality: PlaybackQuality::Original,
        }
    }
}

/// 播放解析结果
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybackInfo {
    pub media_url: String,
    #[serde(default)]
    pub http_headers: Vec<(String, String)>,
    #[serde(default)]
    pub is_strm_redirect: bool,
    #[serde(default)]
    pub is_transcoding: bool,
    #[serde(default)]
    pub active_quality: PlaybackQuality,
    #[serde(default)]
    pub external_subtitles: Vec<ExternalSubtitleTrack>,
    #[serde(default)]
    pub start_position_sec: f64,
    #[serde(default)]
    pub route_id: Option<String>,
    #[serde(default)]
    pub media_source_id: Option<String>,
}

/// 媒体库排序维度
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemSortBy {
    #[default]
    DateCreated,
    Rating,
    PremiereDate,
    SortName,
}

impl ItemSortBy {
    pub const ALL: &'static [ItemSortBy] = &[
        Self::DateCreated,
        Self::Rating,
        Self::PremiereDate,
        Self::SortName,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::DateCreated => "入库时间",
            Self::Rating => "评分",
            Self::PremiereDate => "上映日期",
            Self::SortName => "名称",
        }
    }

    pub fn emby_field(self) -> &'static str {
        match self {
            Self::DateCreated => "DateCreated,SortName",
            Self::Rating => "CommunityRating,SortName",
            Self::PremiereDate => "PremiereDate,SortName",
            Self::SortName => "SortName",
        }
    }
}

/// 媒体库查询与多维筛选条件
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemQuery {
    #[serde(default)]
    pub library_id: Option<String>,
    #[serde(default)]
    pub media_kind: Option<MediaKind>,
    #[serde(default)]
    pub search_term: Option<String>,
    #[serde(default)]
    pub genre: Option<String>,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub person_id: Option<String>,
    #[serde(default)]
    pub only_unplayed: bool,
    #[serde(default)]
    pub only_favorite: bool,
    #[serde(default)]
    pub sort_by: ItemSortBy,
    #[serde(default = "default_sort_desc")]
    pub sort_desc: bool,
    #[serde(default)]
    pub start_index: usize,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

fn default_sort_desc() -> bool {
    true
}

fn default_limit() -> usize {
    60
}

impl Default for ItemQuery {
    fn default() -> Self {
        Self {
            library_id: None,
            media_kind: None,
            search_term: None,
            genre: None,
            year: None,
            person_id: None,
            only_unplayed: false,
            only_favorite: false,
            sort_by: ItemSortBy::DateCreated,
            sort_desc: true,
            start_index: 0,
            limit: 60,
        }
    }
}

/// 分页查询结果
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PagedResult<T> {
    pub items: Vec<T>,
    pub total_count: usize,
}

/// 播放进度上报结构
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProgressReport {
    pub item_id: String,
    #[serde(default)]
    pub media_source_id: Option<String>,
    pub position_sec: f64,
    pub duration_sec: f64,
    pub paused: bool,
    pub is_stopped: bool,
}

/// 片头/片尾跳过段类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipSegmentKind {
    Intro,
    Outro,
}

/// 跳过段区间
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkipSegment {
    pub kind: SkipSegmentKind,
    pub start_sec: f64,
    pub end_sec: f64,
}

/// 在线字幕检索结果项（服务端远程字幕 / OpenSubtitles）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnlineSubtitleItem {
    pub id: String,
    pub title: String,
    pub lang: String,
    pub format: String,
    pub source: String,
    #[serde(default)]
    pub download_url: Option<String>,
    #[serde(default)]
    pub downloads: Option<u64>,
}

/// Jellyfin / 兼容服务 Trickplay 进度条缩略图雪碧图元数据
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrickplayInfo {
    pub width: u32,
    pub height: u32,
    pub tile_width: u32,
    pub tile_height: u32,
    pub interval_ms: u32,
    pub thumbnail_count: u32,
    pub tile_url_template: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_episode(id: &str) -> MediaItem {
        MediaItem {
            id: id.into(),
            server_id: "srv1".into(),
            server_name: "测试服".into(),
            provider_kind: ProviderKind::Emby,
            title: "第 1 集".into(),
            original_title: None,
            kind: MediaKind::Episode,
            year: None,
            community_rating: None,
            overview: String::new(),
            poster_url: None,
            backdrop_url: None,
            still_url: None,
            logo_url: None,
            official_rating: None,
            genres: Vec::new(),
            tmdb_id: None,
            imdb_id: None,
            position_sec: 0.0,
            duration_sec: 0.0,
            played: false,
            favorite: false,
            resolution_tag: None,
            series_id: Some("series1".into()),
            series_name: None,
            season_number: Some(1),
            episode_number: Some(1),
            extra_sources: Vec::new(),
        }
    }

    #[test]
    fn episode_still_url_prefers_explicit_still_and_rejects_inherited_series_poster() {
        let mut ep = sample_episode("ep1");
        ep.still_url = Some("https://emby/Items/ep1/Images/Primary?maxWidth=720&tag=s1".into());
        ep.poster_url = Some("https://emby/Items/ep1/Images/Primary?maxWidth=420&tag=old".into());
        assert_eq!(
            ep.episode_still_url(),
            Some("https://emby/Items/ep1/Images/Primary?maxWidth=720&tag=s1")
        );

        // 无 still_url 时兼容旧缓存中指向本集自身路径的 poster_url
        ep.still_url = None;
        assert_eq!(
            ep.episode_still_url(),
            Some("https://emby/Items/ep1/Images/Primary?maxWidth=420&tag=old")
        );

        // 若 poster_url 继承自整剧 ID，则不应被当作单集剧照返回
        ep.poster_url = Some("https://emby/Items/series1/Images/Primary?maxWidth=420&tag=sp".into());
        assert_eq!(ep.episode_still_url(), None);
    }
}
