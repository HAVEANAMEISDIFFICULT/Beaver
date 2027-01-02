use std::collections::HashMap;
use std::path::{Path, PathBuf};

use regex::RegexBuilder;
use serde::{Deserialize, Serialize};

use crate::media::{FavoriteSortBy, MediaSourceInfo, PlaybackQuality};
use crate::server::ProxyMode;

/// `libmpv` `sub-ass-override` 模式（控制是否覆盖 ASS/SSA 字幕原始样式）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubAssOverride {
    #[default]
    No,
    Yes,
    Scale,
    Force,
    Strip,
}

impl SubAssOverride {
    pub const ALL: &'static [Self] = &[
        Self::No,
        Self::Yes,
        Self::Scale,
        Self::Force,
        Self::Strip,
    ];

    pub fn mpv_value(self) -> &'static str {
        match self {
            Self::No => "no",
            Self::Yes => "yes",
            Self::Scale => "scale",
            Self::Force => "force",
            Self::Strip => "strip",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::No => "No",
            Self::Yes => "Yes",
            Self::Scale => "Scale",
            Self::Force => "Force",
            Self::Strip => "Strip",
        }
    }

    /// 面向用户的简短模式说明
    pub fn description(self) -> &'static str {
        match self {
            Self::No => "保留原特效与样式",
            Self::Yes => "覆盖基础样式，保留特效",
            Self::Scale => "仅应用缩放倍率",
            Self::Force => "强制套用全部自定义样式",
            Self::Strip => "剥离全部 ASS 特效与样式",
        }
    }
}

/// 单套字幕样式预设（支持 1 / 2 两套槽位自由切换）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubtitleStylePreset {
    pub font_family: String,
    pub font_size: u32,
    pub pos: u32,
    pub border_size: u32,
    pub shadow_offset: u32,
    /// 字幕缩放百分比（如 `100` 表示 `1.0x`，范围 `40..=250`）
    pub scale_pct: u32,
    pub bold: bool,
    pub ass_override: SubAssOverride,
}

impl Default for SubtitleStylePreset {
    fn default() -> Self {
        Self {
            font_family: "sans-serif".to_string(),
            font_size: 40,
            pos: 100,
            border_size: 3,
            shadow_offset: 0,
            scale_pct: 100,
            bold: false,
            ass_override: SubAssOverride::No,
        }
    }
}

impl SubtitleStylePreset {
    /// 夹紧所有数值字段并规范化空字体名
    pub fn normalized(&self) -> Self {
        let family = self.font_family.trim();
        Self {
            font_family: if family.is_empty() {
                "sans-serif".to_string()
            } else {
                family.to_string()
            },
            font_size: self.font_size.clamp(16, 100),
            pos: self.pos.clamp(0, 150),
            border_size: self.border_size.clamp(0, 10),
            shadow_offset: self.shadow_offset.clamp(0, 10),
            scale_pct: self.scale_pct.clamp(40, 250),
            bold: self.bold,
            ass_override: self.ass_override,
        }
    }

    pub fn scale_factor(&self) -> f64 {
        (self.scale_pct.clamp(40, 250) as f64) / 100.0
    }

    pub fn scale_label(&self) -> String {
        format!("{:.1}x", self.scale_factor())
    }
}

/// 媒体服务器客户端请求身份（控制 HTTP User-Agent 与 Emby/Jellyfin 客户端标识）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestIdentity {
    #[default]
    Hills,
    Beaver,
}

impl RequestIdentity {
    pub const ALL: &'static [Self] = &[Self::Hills, Self::Beaver];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Hills => "Hills",
            Self::Beaver => "Beaver",
        }
    }

    pub fn user_agent(self) -> &'static str {
        match self {
            Self::Hills => "Hills Windows/1.7.3",
            Self::Beaver => concat!("Beaver/", env!("CARGO_PKG_VERSION")),
        }
    }

    pub fn client_name(self) -> &'static str {
        match self {
            Self::Hills => "Hills Windows",
            Self::Beaver => "Beaver",
        }
    }

    pub fn client_version(self) -> &'static str {
        match self {
            Self::Hills => "1.7.3",
            Self::Beaver => env!("CARGO_PKG_VERSION"),
        }
    }

    pub fn device_id_prefix(self) -> &'static str {
        match self {
            Self::Hills => "hills-win",
            Self::Beaver => "beaver-win",
        }
    }

    pub fn to_u8(self) -> u8 {
        match self {
            Self::Hills => 0,
            Self::Beaver => 1,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Beaver,
            _ => Self::Hills,
        }
    }
}

/// 视频渲染输出驱动（libmpv `vo`）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoOutputDriver {
    #[default]
    GpuNext,
    Gpu,
}

impl VideoOutputDriver {
    pub const ALL: &'static [Self] = &[Self::GpuNext, Self::Gpu];

    pub fn mpv_vo(self) -> &'static str {
        match self {
            Self::GpuNext => "gpu-next",
            Self::Gpu => "gpu",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::GpuNext => "gpu-next",
            Self::Gpu => "gpu",
        }
    }
}

/// 片头/片尾跳过标记策略
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipMarkerMode {
    #[default]
    Manual,
    Auto,
    Off,
}

impl SkipMarkerMode {
    pub const ALL: &'static [Self] = &[Self::Off, Self::Manual, Self::Auto];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Manual => "手动按钮",
            Self::Auto => "自动跳过",
            Self::Off => "关闭",
        }
    }
}

/// 将字幕字号标签映射为 `libmpv` `sub-scale` 缩放倍率
pub fn subtitle_font_scale(label: &str) -> f64 {
    match label.trim() {
        "小" => 0.8,
        "大" => 1.2,
        "超大" => 1.45,
        _ => 1.0,
    }
}

/// 解析默认倍速标签（如 `"1.25x"` -> `1.25`），夹紧在 `[0.5, 2.5]`
pub fn parse_default_speed(label: &str) -> f64 {
    let cleaned = label.trim().trim_end_matches(['x', 'X']).trim();
    cleaned
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0.5, 2.5))
        .unwrap_or(1.0)
}

/// 根据换行/逗号分隔的关键词或 `/正则/` 规则，在片源列表中匹配首个首选版本索引
pub fn match_preferred_version(sources: &[MediaSourceInfo], rules_text: &str) -> Option<usize> {
    if sources.is_empty() {
        return None;
    }
    for raw_rule in rules_text.split(['\n', '\r', ',', '，']) {
        let rule = raw_rule.trim();
        if rule.is_empty() {
            continue;
        }
        let is_regex = rule.len() >= 2 && rule.starts_with('/') && rule.ends_with('/');
        if is_regex {
            let pattern = &rule[1..rule.len() - 1];
            let Ok(re) = RegexBuilder::new(pattern).case_insensitive(true).build() else {
                continue;
            };
            if let Some(idx) = sources.iter().position(|src| re.is_match(&source_haystack(src))) {
                return Some(idx);
            }
        } else {
            let needle = rule.to_lowercase();
            if let Some(idx) = sources
                .iter()
                .position(|src| source_haystack(src).to_lowercase().contains(&needle))
            {
                return Some(idx);
            }
        }
    }
    None
}

fn source_haystack(src: &MediaSourceInfo) -> String {
    let mut parts = vec![src.name.clone(), src.container.clone()];
    for st in &src.streams {
        if st.kind.eq_ignore_ascii_case("Video") {
            if !st.display_title.trim().is_empty() {
                parts.push(st.display_title.clone());
            }
            if !st.codec.trim().is_empty() {
                parts.push(st.codec.clone());
            }
        }
    }
    parts.join(" ")
}

/// 按 ISO-639 语言码及音字标题关键词匹配首选语言（支持 `zh` / `zh-hans` / `zh-hant` / `ja` / `en` / `ko`）
pub fn match_language_code(lang: Option<&str>, title: Option<&str>, pref: &str) -> bool {
    let p = pref.trim().to_ascii_lowercase();
    if p.is_empty() || p == "default" || p == "off" {
        return false;
    }
    let l = lang.unwrap_or("").trim().to_ascii_lowercase();
    let t = title.unwrap_or("").trim().to_lowercase();

    let is_zh = matches!(
        l.as_str(),
        "zh" | "zho" | "chi" | "zh-cn" | "zh-sg" | "zh-tw" | "zh-hk" | "zh-hans" | "zh-hant"
            | "chs" | "cht" | "cmn" | "yue" | "sc" | "tc"
    ) || t.contains("chinese")
        || t.contains("中文")
        || t.contains("国语")
        || t.contains("粤语")
        || t.contains("简体")
        || t.contains("繁体")
        || t.contains("繁體")
        || t.contains("简中")
        || t.contains("繁中")
        || t.contains("中字")
        || t.contains("chs")
        || t.contains("cht")
        || t.contains("gb");

    match p.as_str() {
        "zh" => is_zh,
        "zh-hans" => {
            matches!(l.as_str(), "zh-cn" | "zh-sg" | "zh-hans" | "chs" | "sc")
                || t.contains("简体")
                || t.contains("简中")
                || t.contains("简日")
                || t.contains("chs")
                || t.contains("hans")
                || t.contains("simplified")
        }
        "zh-hant" => {
            matches!(l.as_str(), "zh-tw" | "zh-hk" | "zh-hant" | "cht" | "tc")
                || t.contains("繁体")
                || t.contains("繁體")
                || t.contains("繁中")
                || t.contains("繁日")
                || t.contains("cht")
                || t.contains("hant")
                || t.contains("traditional")
        }
        "ja" => {
            matches!(l.as_str(), "ja" | "jpn" | "jp" | "ja-jp")
                || t.contains("japanese")
                || t.contains("日语")
                || t.contains("日語")
                || t.contains("日本語")
        }
        "en" => {
            matches!(l.as_str(), "en" | "eng" | "en-us" | "en-gb")
                || t.contains("english")
                || t.contains("英语")
                || t.contains("英文")
        }
        "ko" => {
            matches!(l.as_str(), "ko" | "kor" | "kr" | "ko-kr")
                || t.contains("korean")
                || t.contains("韩语")
                || t.contains("韩文")
                || t.contains("한국어")
        }
        _ => l == p || t.contains(&p),
    }
}

/// 视频渲染后端（libmpv gpu-api）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoBackend {
    #[default]
    D3d11,
    Vulkan,
}

impl VideoBackend {
    pub fn mpv_gpu_api(self) -> &'static str {
        match self {
            Self::D3d11 => "d3d11",
            Self::Vulkan => "vulkan",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::D3d11 => "D3D11",
            Self::Vulkan => "Vulkan",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::D3d11 => Self::Vulkan,
            Self::Vulkan => Self::D3d11,
        }
    }
}

/// HDR 显示策略
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HdrMode {
    /// 自动直通：启用 target-colorspace-hint=yes，配合 libplacebo 还原杜比视界 P5
    #[default]
    AutoPassthrough,
    /// 强制 SDR 动态色调映射
    ForceSdrToneMap,
}

impl HdrMode {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::AutoPassthrough => "自动 HDR",
            Self::ForceSdrToneMap => "普通屏幕优化",
        }
    }

    /// 面向普通用户的适用场景说明
    pub fn description(self) -> &'static str {
        match self {
            Self::AutoPassthrough => "HDR 屏幕原画输出",
            Self::ForceSdrToneMap => "转 SDR 防发灰过暗",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::AutoPassthrough => Self::ForceSdrToneMap,
            Self::ForceSdrToneMap => Self::AutoPassthrough,
        }
    }
}

/// Anime4K 超分辨率着色器预设
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anime4kPreset {
    #[default]
    Off,
    ModeAFast,
    ModeAHq,
    ModeBFast,
    ModeCHq,
}

impl Anime4kPreset {
    pub const ALL: &'static [Anime4kPreset] = &[
        Self::Off,
        Self::ModeAFast,
        Self::ModeAHq,
        Self::ModeBFast,
        Self::ModeCHq,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Off => "关闭",
            Self::ModeAFast => "清晰修复（流畅）",
            Self::ModeAHq => "清晰修复（高画质）",
            Self::ModeBFast => "柔和增强（流畅）",
            Self::ModeCHq => "超分降噪（高画质）",
        }
    }

    /// 面向普通用户的适用场景说明
    pub fn description(self) -> &'static str {
        match self {
            Self::Off => "原画输出",
            Self::ModeAFast => "模糊/低码率 · 省性能",
            Self::ModeAHq => "模糊/低码率 · 强修复",
            Self::ModeBFast => "常规动漫 · 保留细节",
            Self::ModeCHq => "高清/蓝光 · 纯净锐化",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::ModeAFast,
            Self::ModeAFast => Self::ModeAHq,
            Self::ModeAHq => Self::ModeBFast,
            Self::ModeBFast => Self::ModeCHq,
            Self::ModeCHq => Self::Off,
        }
    }

    /// 返回 `assets/shaders/` 下真实存在的 GLSL 着色器文件链
    pub fn shader_filenames(self) -> &'static [&'static str] {
        match self {
            Self::Off => &[],
            Self::ModeAFast => &[
                "Anime4K_Clamp_Highlights.glsl",
                "Anime4K_Restore_CNN_M.glsl",
                "Anime4K_Upscale_CNN_x2_M.glsl",
                "Anime4K_AutoDownscalePre_x2.glsl",
                "Anime4K_AutoDownscalePre_x4.glsl",
                "Anime4K_Upscale_CNN_x2_S.glsl",
            ],
            Self::ModeAHq => &[
                "Anime4K_Clamp_Highlights.glsl",
                "Anime4K_Restore_CNN_VL.glsl",
                "Anime4K_Upscale_CNN_x2_VL.glsl",
                "Anime4K_AutoDownscalePre_x2.glsl",
                "Anime4K_AutoDownscalePre_x4.glsl",
                "Anime4K_Upscale_CNN_x2_M.glsl",
            ],
            Self::ModeBFast => &[
                "Anime4K_Clamp_Highlights.glsl",
                "Anime4K_Restore_CNN_Soft_M.glsl",
                "Anime4K_Upscale_CNN_x2_M.glsl",
                "Anime4K_AutoDownscalePre_x2.glsl",
                "Anime4K_AutoDownscalePre_x4.glsl",
                "Anime4K_Upscale_CNN_x2_S.glsl",
            ],
            Self::ModeCHq => &[
                "Anime4K_Clamp_Highlights.glsl",
                "Anime4K_Upscale_Denoise_CNN_x2_VL.glsl",
                "Anime4K_AutoDownscalePre_x2.glsl",
                "Anime4K_AutoDownscalePre_x4.glsl",
                "Anime4K_Upscale_CNN_x2_M.glsl",
            ],
        }
    }

    /// 基于给定着色器目录解析出完整文件路径列表
    pub fn resolve_shader_paths(self, shader_dir: &Path) -> Vec<PathBuf> {
        self.shader_filenames()
            .iter()
            .map(|name| shader_dir.join(name))
            .collect()
    }
}

/// 持久化到 SQLite 的全局播放与缓存偏好设置
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppPlaybackPrefs {
    #[serde(default)]
    pub video_backend: VideoBackend,
    #[serde(default)]
    pub hdr_mode: HdrMode,
    #[serde(default)]
    pub anime4k_preset: Anime4kPreset,
    #[serde(default = "default_image_cache_budget_mb")]
    pub image_cache_budget_mb: u64,
}

fn default_image_cache_budget_mb() -> u64 {
    512
}

impl Default for AppPlaybackPrefs {
    fn default() -> Self {
        Self {
            video_backend: VideoBackend::D3d11,
            hdr_mode: HdrMode::AutoPassthrough,
            anime4k_preset: Anime4kPreset::Off,
            image_cache_budget_mb: default_image_cache_budget_mb(),
        }
    }
}

/// 点击剧集海报时的默认行为
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeriesClickAction {
    #[default]
    Detail,
    Play,
}

impl SeriesClickAction {
    pub const ALL: &'static [Self] = &[Self::Detail, Self::Play];
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Detail => "媒体详情",
            Self::Play => "立即播放",
        }
    }
}

/// 详情页与 Hero 标题样式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetailTitleStyle {
    #[default]
    PreferLogo,
    AlwaysText,
}

impl DetailTitleStyle {
    pub const ALL: &'static [Self] = &[Self::PreferLogo, Self::AlwaysText];
    pub fn display_name(self) -> &'static str {
        match self {
            Self::PreferLogo => "优先显示 Logo",
            Self::AlwaysText => "始终显示文字标题",
        }
    }
}

/// 详情页演职员头像样式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CastAvatarStyle {
    #[default]
    Circle,
    RoundedCard,
}

impl CastAvatarStyle {
    pub const ALL: &'static [Self] = &[Self::Circle, Self::RoundedCard];
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Circle => "圆形",
            Self::RoundedCard => "圆角卡片",
        }
    }
}

/// 选集卡片背景图优先级
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EpisodeBackdropStyle {
    #[default]
    PreferSeries,
    PreferEpisode,
}

impl EpisodeBackdropStyle {
    pub const ALL: &'static [Self] = &[Self::PreferSeries, Self::PreferEpisode];
    pub fn display_name(self) -> &'static str {
        match self {
            Self::PreferSeries => "优先整剧",
            Self::PreferEpisode => "优先单集",
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_ui_language() -> String {
    "zh-CN".to_string()
}
fn default_sync_threshold_pct() -> u8 {
    85
}
fn default_route_ping_timeout_sec() -> u8 {
    5
}
fn default_osd_auto_hide_sec() -> u8 {
    3
}
fn default_speed_str() -> String {
    "1.0x".to_string()
}
fn default_hwdec_mode() -> String {
    "auto-safe".to_string()
}
fn default_disk_cache_mb() -> u64 {
    1024
}
fn default_player_cache_max_mb() -> u64 {
    650
}
fn default_player_cache_max_secs() -> u64 {
    600
}
fn default_subtitle_font_size() -> String {
    "标准".to_string()
}
fn default_external_player() -> String {
    "builtin".to_string()
}
fn default_danmaku_area() -> String {
    "半屏".to_string()
}
fn default_danmaku_opacity_pct() -> u8 {
    90
}
fn default_pref_lang() -> String {
    "default".to_string()
}
fn default_pref_sub2_lang() -> String {
    "off".to_string()
}
fn default_scale_mode_str() -> String {
    "fit".to_string()
}
fn default_cache_ttl_days() -> u32 {
    30
}

/// 主页服务器面板排序方式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerListSort {
    #[default]
    Default,
    Name,
    LastWatched,
}

impl ServerListSort {
    pub const ALL: &'static [Self] = &[Self::Default, Self::Name, Self::LastWatched];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Default => "默认排序",
            Self::Name => "按名称",
            Self::LastWatched => "按最近观看",
        }
    }
}

/// 主页服务器面板列表密度
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerListMode {
    #[default]
    Comfortable,
    Compact,
}

impl ServerListMode {
    pub const ALL: &'static [Self] = &[Self::Comfortable, Self::Compact];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Comfortable => "卡片模式",
            Self::Compact => "紧凑列表",
        }
    }
}

/// 单台服务器的扩展显示与播放偏好
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerExtraPrefs {
    pub is_private: bool,
    pub strm_direct_play: bool,
    pub disable_preload: bool,
}

impl Default for ServerExtraPrefs {
    fn default() -> Self {
        Self {
            is_private: false,
            strm_direct_play: true,
            disable_preload: false,
        }
    }
}

/// 统一持久化到 SQLite (`app_settings_v1`) 的全局设置模型
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    // ── 通用 / 常规 ──────────────────────────────────────────────
    pub auto_rotate_hero: bool,
    pub ui_language: String,
    pub data_cache_enabled: bool,
    pub data_cache_ttl_days: u32,
    pub image_cache_ttl_days: u32,
    // ── 主页服务器面板偏好 ───────────────────────────────────────
    pub server_list_sort: ServerListSort,
    pub server_list_mode: ServerListMode,
    pub server_show_username: bool,
    pub server_show_last_watched: bool,
    pub server_show_media_count: bool,
    pub server_show_private: bool,
    pub server_extra_prefs: HashMap<String, ServerExtraPrefs>,

    // ── 通用 / 媒体库 ────────────────────────────────────────────
    pub remember_library_tab: bool,
    pub hide_library_rows: bool,
    pub hide_continue_watching: bool,
    pub hide_daily_recommend: bool,
    pub daily_recommend_filters: String,
    pub series_click_action: SeriesClickAction,
    pub detail_title_style: DetailTitleStyle,
    pub cast_avatar_style: CastAvatarStyle,
    pub episode_backdrop_style: EpisodeBackdropStyle,
    #[serde(default)]
    pub favorite_sort_by: FavoriteSortBy,
    #[serde(default = "default_true")]
    pub favorite_sort_desc: bool,

    // ── 通用 / 备份与同步 / 网络 ─────────────────────────────────
    pub webdav_url: String,
    pub sync_auto_scrobble: bool,
    pub sync_threshold_pct: u8,
    pub request_identity: RequestIdentity,
    pub global_proxy_mode: ProxyMode,
    pub route_ping_timeout_sec: u8,
    pub strm_strip_cross_origin_token: bool,

    // ── 播放器 / 交互与配置与缓存 ────────────────────────────────
    pub osd_auto_hide_sec: u8,
    pub click_canvas_pause: bool,
    pub prevent_sleep: bool,
    pub default_speed: String,
    pub vo_driver: VideoOutputDriver,
    pub video_backend: VideoBackend,
    pub d3d11_adapter: String,
    pub default_playback_quality: PlaybackQuality,
    pub hdr_mode: HdrMode,
    pub anime4k_preset: Anime4kPreset,
    pub hwdec_mode: String,
    pub start_fullscreen: bool,
    pub hide_main_on_play: bool,
    pub preferred_audio_lang: String,
    pub preferred_subtitle_lang: String,
    pub preferred_secondary_subtitle_lang: String,
    pub server_skip_mode: SkipMarkerMode,
    pub introdb_skip_mode: SkipMarkerMode,
    pub preferred_version_rules: String,
    pub show_trickplay_thumbnails: bool,
    pub show_chapter_markers: bool,
    pub remember_scale_mode: bool,
    pub last_scale_mode: String,
    pub low_quality_decode: bool,
    pub force_stereo_audio: bool,
    pub stretch_image_subs: bool,
    pub enable_mpv_log: bool,
    pub disk_cache_mb: u64,
    pub player_cache_max_mb: u64,
    pub player_cache_max_secs: u64,
    pub player_disk_cache_gb: u64,
    pub player_cache_dir: String,
    pub preload_next_episode: bool,
    pub image_cache_budget_mb: u64,

    // ── 播放器 / 字幕与外调与弹幕 ────────────────────────────────
    pub protect_ass_effects: bool,
    pub subtitle_font_size: String,
    pub subtitle_active_preset: u8,
    pub subtitle_presets: [SubtitleStylePreset; 2],
    pub dual_subtitle: bool,
    pub online_sub_server: bool,
    pub online_sub_opensubtitles: bool,
    pub external_player: String,
    pub danmaku_enabled_default: bool,
    pub danmaku_area: String,
    pub danmaku_opacity_pct: u8,
    pub custom_danmu_api_url: String,
    #[serde(default)]
    pub dandanplay_app_id: String,
    pub danmaku_block_keywords: String,
    pub danmaku_block_top: bool,
    pub danmaku_block_bottom: bool,
    pub danmaku_block_color: bool,
    // M3 外调播放器路径与 WebDAV 用户名
    pub external_mpv_path: String,
    pub external_potplayer_path: String,
    pub webdav_username: String,
    // M4 桌面生态
    pub enable_system_tray: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            auto_rotate_hero: default_true(),
            ui_language: default_ui_language(),
            data_cache_enabled: default_true(),
            data_cache_ttl_days: default_cache_ttl_days(),
            image_cache_ttl_days: default_cache_ttl_days(),
            server_list_sort: ServerListSort::Default,
            server_list_mode: ServerListMode::Comfortable,
            server_show_username: false,
            server_show_last_watched: true,
            server_show_media_count: false,
            server_show_private: false,
            server_extra_prefs: HashMap::new(),

            remember_library_tab: default_true(),
            hide_library_rows: false,
            hide_continue_watching: false,
            hide_daily_recommend: false,
            daily_recommend_filters: String::new(),
            series_click_action: SeriesClickAction::default(),
            detail_title_style: DetailTitleStyle::default(),
            cast_avatar_style: CastAvatarStyle::default(),
            episode_backdrop_style: EpisodeBackdropStyle::default(),
            favorite_sort_by: FavoriteSortBy::default(),
            favorite_sort_desc: true,

            webdav_url: String::new(),
            sync_auto_scrobble: default_true(),
            sync_threshold_pct: default_sync_threshold_pct(),
            request_identity: RequestIdentity::default(),
            global_proxy_mode: ProxyMode::System,
            route_ping_timeout_sec: default_route_ping_timeout_sec(),
            strm_strip_cross_origin_token: default_true(),

            osd_auto_hide_sec: default_osd_auto_hide_sec(),
            click_canvas_pause: default_true(),
            prevent_sleep: default_true(),
            default_speed: default_speed_str(),
            vo_driver: VideoOutputDriver::default(),
            video_backend: VideoBackend::D3d11,
            d3d11_adapter: String::new(),
            default_playback_quality: PlaybackQuality::Original,
            hdr_mode: HdrMode::AutoPassthrough,
            anime4k_preset: Anime4kPreset::Off,
            hwdec_mode: default_hwdec_mode(),
            start_fullscreen: false,
            hide_main_on_play: false,
            preferred_audio_lang: default_pref_lang(),
            preferred_subtitle_lang: default_pref_lang(),
            preferred_secondary_subtitle_lang: default_pref_sub2_lang(),
            server_skip_mode: SkipMarkerMode::Manual,
            introdb_skip_mode: SkipMarkerMode::Off,
            preferred_version_rules: String::new(),
            show_trickplay_thumbnails: default_true(),
            show_chapter_markers: default_true(),
            remember_scale_mode: false,
            last_scale_mode: default_scale_mode_str(),
            low_quality_decode: false,
            force_stereo_audio: false,
            stretch_image_subs: false,
            enable_mpv_log: false,
            disk_cache_mb: default_disk_cache_mb(),
            player_cache_max_mb: default_player_cache_max_mb(),
            player_cache_max_secs: default_player_cache_max_secs(),
            player_disk_cache_gb: 0,
            player_cache_dir: String::new(),
            preload_next_episode: default_true(),
            image_cache_budget_mb: default_image_cache_budget_mb(),

            protect_ass_effects: default_true(),
            subtitle_font_size: default_subtitle_font_size(),
            subtitle_active_preset: 0,
            subtitle_presets: [SubtitleStylePreset::default(), SubtitleStylePreset::default()],
            dual_subtitle: false,
            online_sub_server: default_true(),
            online_sub_opensubtitles: false,
            external_player: default_external_player(),
            danmaku_enabled_default: default_true(),
            danmaku_area: default_danmaku_area(),
            danmaku_opacity_pct: default_danmaku_opacity_pct(),
            custom_danmu_api_url: String::new(),
            dandanplay_app_id: String::new(),
            danmaku_block_keywords: String::new(),
            danmaku_block_top: false,
            danmaku_block_bottom: false,
            danmaku_block_color: false,
            external_mpv_path: String::new(),
            external_potplayer_path: String::new(),
            webdav_username: String::new(),
            enable_system_tray: default_true(),
        }
    }
}

impl AppSettings {
    /// 获取当前激活的字幕预设槽位索引（`0` 或 `1`）
    pub fn active_subtitle_preset_index(&self) -> usize {
        (self.subtitle_active_preset as usize).min(1)
    }

    /// 获取当前激活的字幕样式预设
    pub fn active_subtitle_preset(&self) -> &SubtitleStylePreset {
        &self.subtitle_presets[self.active_subtitle_preset_index()]
    }

    /// 可变获取当前激活的字幕样式预设
    pub fn active_subtitle_preset_mut(&mut self) -> &mut SubtitleStylePreset {
        let idx = self.active_subtitle_preset_index();
        &mut self.subtitle_presets[idx]
    }

    /// 获取指定服务器的扩展偏好（缺失时返回默认值）
    pub fn extra_for_server(&self, server_id: &str) -> ServerExtraPrefs {
        self.server_extra_prefs
            .get(server_id)
            .cloned()
            .unwrap_or_default()
    }

    /// 可变获取指定服务器的扩展偏好（缺失时自动插入默认值）
    pub fn extra_for_server_mut(&mut self, server_id: &str) -> &mut ServerExtraPrefs {
        self.server_extra_prefs
            .entry(server_id.to_string())
            .or_default()
    }

    /// 返回当前生效的播放器磁盘缓存目录（自定义为空时使用绿色便携默认目录）
    pub fn effective_player_cache_dir(&self) -> PathBuf {
        let custom = self.player_cache_dir.trim();
        if custom.is_empty() {
            crate::paths::player_cache_dir()
        } else {
            PathBuf::from(custom)
        }
    }

    /// 抽取与旧 `AppPlaybackPrefs` 对应的子集，便于向后兼容持久化
    pub fn to_playback_prefs(&self) -> AppPlaybackPrefs {
        AppPlaybackPrefs {
            video_backend: self.video_backend,
            hdr_mode: self.hdr_mode,
            anime4k_preset: self.anime4k_preset,
            image_cache_budget_mb: self.image_cache_budget_mb,
        }
    }

    /// 按换行与中英文逗号拆分每日推荐过滤词（已去除空项并转小写）
    pub fn recommend_filter_tokens(&self) -> Vec<String> {
        self.daily_recommend_filters
            .split(|c: char| c == '\n' || c == '\r' || c == ',' || c == '，' || c == ';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase)
            .collect()
    }

    /// 按换行与中英文逗号拆分弹幕屏蔽关键词/正则
    pub fn danmaku_block_tokens(&self) -> Vec<String> {
        self.danmaku_block_keywords
            .split(|c: char| c == '\n' || c == '\r' || c == ',' || c == '，' || c == ';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_prefs_roundtrip_json() {
        let prefs = AppPlaybackPrefs {
            video_backend: VideoBackend::Vulkan,
            hdr_mode: HdrMode::ForceSdrToneMap,
            anime4k_preset: Anime4kPreset::ModeAHq,
            image_cache_budget_mb: 1024,
        };
        let json = serde_json::to_string(&prefs).expect("serialize prefs");
        let back: AppPlaybackPrefs = serde_json::from_str(&json).expect("deserialize prefs");
        assert_eq!(prefs, back);

        // 验证旧/空 JSON 向后兼容默认值
        let fallback: AppPlaybackPrefs = serde_json::from_str("{}").expect("empty prefs");
        assert_eq!(fallback, AppPlaybackPrefs::default());
    }

    #[test]
    fn app_settings_roundtrip_and_default() {
        let mut settings = AppSettings::default();
        settings.hide_continue_watching = true;
        settings.series_click_action = SeriesClickAction::Play;
        settings.detail_title_style = DetailTitleStyle::AlwaysText;
        settings.cast_avatar_style = CastAvatarStyle::RoundedCard;
        settings.episode_backdrop_style = EpisodeBackdropStyle::PreferEpisode;
        settings.daily_recommend_filters = "R\n恐怖，惊悚".into();
        settings.player_cache_max_mb = 900;
        settings.player_cache_max_secs = 480;
        settings.player_disk_cache_gb = 4;
        settings.player_cache_dir = r"D:\Cache\BeaverMpv".into();
        settings.data_cache_enabled = false;
        settings.data_cache_ttl_days = 7;
        settings.image_cache_ttl_days = 14;
        settings.server_list_sort = ServerListSort::LastWatched;
        settings.server_list_mode = ServerListMode::Compact;
        settings.server_show_username = true;
        settings.server_show_last_watched = false;
        settings.server_show_media_count = true;
        settings.server_show_private = true;
        settings.extra_for_server_mut("srv-1").is_private = true;
        settings.extra_for_server_mut("srv-1").disable_preload = true;

        let json = serde_json::to_string(&settings).expect("serialize settings");
        let restored: AppSettings = serde_json::from_str(&json).expect("deserialize settings");
        assert_eq!(settings, restored);
        assert!(restored.extra_for_server("srv-1").is_private);
        assert!(restored.extra_for_server("srv-1").disable_preload);
        assert!(!restored.extra_for_server("missing").is_private);
        assert_eq!(
            restored.effective_player_cache_dir(),
            PathBuf::from(r"D:\Cache\BeaverMpv")
        );
        assert_eq!(
            restored.recommend_filter_tokens(),
            vec!["r", "恐怖", "惊悚"]
        );

        let empty: AppSettings = serde_json::from_str("{}").expect("empty settings");
        assert_eq!(empty, AppSettings::default());
        assert!(empty.data_cache_enabled);
        assert_eq!(empty.data_cache_ttl_days, 30);
        assert_eq!(empty.image_cache_ttl_days, 30);
        assert_eq!(empty.server_list_sort, ServerListSort::Default);
        assert_eq!(empty.server_list_mode, ServerListMode::Comfortable);
        assert!(!empty.server_show_username);
        assert!(empty.server_show_last_watched);
        assert!(!empty.server_show_media_count);
        assert!(!empty.server_show_private);
        assert_eq!(empty.player_cache_max_mb, 650);
        assert_eq!(empty.player_cache_max_secs, 600);
        assert_eq!(empty.player_disk_cache_gb, 0);
        assert_eq!(
            empty.effective_player_cache_dir(),
            crate::paths::player_cache_dir()
        );
    }

    #[test]
    fn anime4k_presets_map_to_existing_shaders() {
        let shader_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("shaders");

        for &preset in Anime4kPreset::ALL {
            let names = preset.shader_filenames();
            if preset == Anime4kPreset::Off {
                assert!(names.is_empty());
                continue;
            }
            assert!(!names.is_empty(), "{preset:?} should contain shaders");
            for path in preset.resolve_shader_paths(&shader_dir) {
                assert!(
                    path.exists(),
                    "shader file missing for {preset:?}: {}",
                    path.display()
                );
            }
        }
    }

    #[test]
    fn preferred_version_and_language_matchers_work() {
        use crate::media::MediaStreamInfo;
        let sources = vec![
            MediaSourceInfo {
                id: "1".into(),
                name: "Movie.1080p.x264.mkv".into(),
                container: "mkv".into(),
                size_bytes: None,
                bitrate: None,
                is_remote_strm: false,
                direct_stream_url: None,
                streams: vec![MediaStreamInfo {
                    index: 0,
                    kind: "Video".into(),
                    display_title: "1080p H264".into(),
                    title: None,
                    language: None,
                    display_language: None,
                    codec: "h264".into(),
                    pixel_format: None,
                    video_range: None,
                    bit_depth: None,
                    width: None,
                    height: None,
                    aspect_ratio: None,
                    frame_rate: None,
                    bitrate: None,
                    channels: None,
                    sample_rate: None,
                    is_default: true,
                    is_external: false,
                }],
            },
            MediaSourceInfo {
                id: "2".into(),
                name: "Movie.2160p.DV.HEVC.mkv".into(),
                container: "mkv".into(),
                size_bytes: None,
                bitrate: None,
                is_remote_strm: false,
                direct_stream_url: None,
                streams: vec![MediaStreamInfo {
                    index: 0,
                    kind: "Video".into(),
                    display_title: "4K HEVC".into(),
                    title: None,
                    language: None,
                    display_language: None,
                    codec: "hevc".into(),
                    pixel_format: None,
                    video_range: None,
                    bit_depth: None,
                    width: None,
                    height: None,
                    aspect_ratio: None,
                    frame_rate: None,
                    bitrate: None,
                    channels: None,
                    sample_rate: None,
                    is_default: true,
                    is_external: false,
                }],
            },
        ];

        assert_eq!(match_preferred_version(&sources, "2160p"), Some(1));
        assert_eq!(match_preferred_version(&sources, "/dv.*hevc/"), Some(1));
        assert_eq!(match_preferred_version(&sources, "4k"), Some(1));
        assert_eq!(match_preferred_version(&sources, "x264"), Some(0));
        assert_eq!(match_preferred_version(&sources, "av1\nnotfound"), None);

        assert!(match_language_code(Some("chi"), None, "zh"));
        assert!(match_language_code(None, Some("简日双语 ASS"), "zh-hans"));
        assert!(match_language_code(Some("zh-TW"), Some("繁体"), "zh-hant"));
        assert!(match_language_code(Some("jpn"), None, "ja"));
        assert!(match_language_code(Some("eng"), None, "en"));
        assert!(!match_language_code(Some("eng"), None, "ja"));
        assert!((subtitle_font_scale("大") - 1.2).abs() < 1e-6);
        assert!((parse_default_speed("1.25x") - 1.25).abs() < 1e-6);
    }

    #[test]
    fn request_identity_metadata_and_serde_roundtrip() {
        assert_eq!(RequestIdentity::default(), RequestIdentity::Hills);
        assert_eq!(RequestIdentity::ALL, &[RequestIdentity::Hills, RequestIdentity::Beaver]);

        let hills = RequestIdentity::Hills;
        assert_eq!(hills.display_name(), "Hills");
        assert_eq!(hills.user_agent(), "Hills Windows/1.7.3");
        assert_eq!(hills.client_name(), "Hills Windows");
        assert_eq!(hills.client_version(), "1.7.3");
        assert_eq!(hills.device_id_prefix(), "hills-win");
        assert_eq!(RequestIdentity::from_u8(hills.to_u8()), hills);

        let beaver = RequestIdentity::Beaver;
        assert_eq!(beaver.display_name(), "Beaver");
        assert_eq!(beaver.user_agent(), concat!("Beaver/", env!("CARGO_PKG_VERSION")));
        assert_eq!(beaver.client_name(), "Beaver");
        assert_eq!(beaver.client_version(), env!("CARGO_PKG_VERSION"));
        assert_eq!(beaver.device_id_prefix(), "beaver-win");
        assert_eq!(RequestIdentity::from_u8(beaver.to_u8()), beaver);
        assert_eq!(RequestIdentity::from_u8(99), RequestIdentity::Hills);

        let empty: AppSettings = serde_json::from_str("{}").expect("empty settings");
        assert_eq!(empty.request_identity, RequestIdentity::Hills);

        let mut s = AppSettings::default();
        s.request_identity = RequestIdentity::Beaver;
        let json = serde_json::to_string(&s).expect("serialize");
        let back: AppSettings = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.request_identity, RequestIdentity::Beaver);
    }

    #[test]
    fn subtitle_style_preset_and_ass_override_roundtrip() {
        assert_eq!(SubAssOverride::default(), SubAssOverride::No);
        assert_eq!(SubAssOverride::ALL.len(), 5);
        assert_eq!(SubAssOverride::No.mpv_value(), "no");
        assert_eq!(SubAssOverride::Yes.mpv_value(), "yes");
        assert_eq!(SubAssOverride::Scale.mpv_value(), "scale");
        assert_eq!(SubAssOverride::Force.mpv_value(), "force");
        assert_eq!(SubAssOverride::Strip.mpv_value(), "strip");

        let p = SubtitleStylePreset {
            font_family: "  Microsoft YaHei  ".into(),
            font_size: 120,
            pos: 180,
            border_size: 15,
            shadow_offset: 12,
            scale_pct: 20,
            bold: true,
            ass_override: SubAssOverride::Force,
        }
        .normalized();
        assert_eq!(p.font_family, "Microsoft YaHei");
        assert_eq!(p.font_size, 100);
        assert_eq!(p.pos, 150);
        assert_eq!(p.border_size, 10);
        assert_eq!(p.shadow_offset, 10);
        assert_eq!(p.scale_pct, 40);
        assert_eq!(p.scale_label(), "0.4x");

        let mut settings = AppSettings::default();
        settings.subtitle_active_preset = 1;
        settings.subtitle_presets[1] = SubtitleStylePreset {
            font_family: "SimHei".into(),
            font_size: 52,
            pos: 92,
            border_size: 2,
            shadow_offset: 3,
            scale_pct: 120,
            bold: true,
            ass_override: SubAssOverride::Strip,
        };
        let json = serde_json::to_string(&settings).expect("serialize");
        let restored: AppSettings = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(restored.active_subtitle_preset_index(), 1);
        assert_eq!(restored.active_subtitle_preset().font_family, "SimHei");
        assert_eq!(restored.active_subtitle_preset().scale_label(), "1.2x");
        assert_eq!(
            restored.active_subtitle_preset().ass_override,
            SubAssOverride::Strip
        );

        // 旧配置缺省字段自动补齐默认值
        let empty: AppSettings = serde_json::from_str("{}").expect("empty");
        assert_eq!(empty.subtitle_active_preset, 0);
        assert_eq!(empty.active_subtitle_preset().font_size, 40);
        assert_eq!(empty.active_subtitle_preset().pos, 100);
        assert_eq!(empty.active_subtitle_preset().border_size, 3);
        assert_eq!(empty.active_subtitle_preset().shadow_offset, 0);
        assert_eq!(empty.active_subtitle_preset().scale_pct, 100);
        assert_eq!(empty.default_playback_quality, PlaybackQuality::Original);
    }

    #[test]
    fn playback_quality_metadata_and_serde_roundtrip() {
        assert_eq!(PlaybackQuality::default(), PlaybackQuality::Original);
        assert_eq!(PlaybackQuality::ALL.len(), 5);
        assert_eq!(PlaybackQuality::Original.max_bitrate(), None);
        assert_eq!(PlaybackQuality::Transcode10M.max_bitrate(), Some(10_000_000));
        assert_eq!(PlaybackQuality::Transcode2M.max_height(), Some(720));

        let mut s = AppSettings::default();
        s.default_playback_quality = PlaybackQuality::Transcode20M;
        let json = serde_json::to_string(&s).expect("serialize");
        let back: AppSettings = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.default_playback_quality, PlaybackQuality::Transcode20M);
    }
}
