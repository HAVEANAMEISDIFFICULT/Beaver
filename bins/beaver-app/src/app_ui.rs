use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use beaver_core::{
    Anime4kPreset, AppSettings, EpisodeBackdropStyle, HdrMode, ItemQuery, MediaDetail, MediaItem,
    MediaKind,
    OnlineSubtitleItem, PlayEpisodeSummary, PlayRouteOption, PlaySessionPayload, PlaybackInfo,
    PlaybackQuality, PlaybackResolveOptions, ProviderKind, ProxyMode, ServerConfig,
    ServerCredentials, ServerRoute, SeriesTree,
    SkipMarkerMode, SubAssOverride, VideoBackend, match_language_code,
    match_preferred_version, mpv_conf_path, mpv_input_conf_path, mpv_logs_dir, parse_default_speed,
};
use beaver_danmaku::{DandanAuth, DanmakuClient, DanmakuQuery};
use beaver_ipc::AppToPlayer;
use beaver_net::{LocalHeaderProxy, RouteLatencyTester};
use beaver_provider::{
    AggregateFeed, EmbyProvider, FnosProvider, HomeFeed, JellyfinProvider, MediaAggregator,
    MediaProvider, SearchResults, fetch_introdb_segments,
};
use beaver_storage::{
    BackupBundle, EncryptedBackupEnvelope, SyncAccount, SyncCredentials, SyncProviderKind,
    decrypt_bundle, encrypt_bundle,
};
use beaver_sync::WebDavClient;
use beaver_win32::{
    BeaverDeepLink, SystemTrayIcon, TrayAction, hide_window_native, is_window_maximized,
    list_d3d11_gpu_adapters, minimize_window_native, open_path_in_shell,
    restore_and_focus_window, show_window_native, toggle_maximize_window_native,
};
use beaver_ui_kit::{
    CANVAS_BG_RGBA, GTV_INK_DARK_RGBA, GTV_PILL_WHITE_RGBA, floating_circle_btn,
    floating_pill_btn, loading_ring_spinner, provider_logo_image,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{InputEvent, InputState},
    slider::{SliderEvent, SliderState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use tracing::warn;
use uuid::Uuid;

use crate::external_player::{
    ExternalLaunchCtx, detect_mpv_exe, detect_potplayer_exe, launch_external_mpv,
    launch_external_potplayer,
};
use crate::motion::{
    DropdownMotion, HeroDragOutcome, HeroMotion, PageTransition, PageTransitionKind,
    SmoothScrollManager, SwitchMotion,
};
use crate::state::{AppRoute, AppServices, SettingsTab};
use crate::supervisor::{PlayerSessionStatus, SupervisorAction};
use crate::views;
use crate::views::aggregate::AggregateTab;
use crate::views::favorites::FavoriteCategory;
use crate::views::server_panel::ServerModal;

use serde::{Deserialize, Serialize};

/// 缓存的媒体库分页首屏数据
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedLibraryPage {
    items: Vec<MediaItem>,
    total: usize,
}

/// 缓存的详情页完整聚合数据（详情 + 季集树）
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedDetailBundle {
    detail: MediaDetail,
    tree: Option<SeriesTree>,
}

/// 后台 tokio 任务完成回传主视图的统一信箱
enum AsyncEvent {
    HomeLoaded {
        req_id: u64,
        aggregate_all: bool,
        server_id: Option<String>,
        feed: HomeFeed,
    },
    AggregateLoaded {
        req_id: u64,
        feed: AggregateFeed,
    },
    FavoritesLoaded {
        req_id: u64,
        server_id: Option<String>,
        items: Vec<MediaItem>,
        warnings: Vec<String>,
    },
    LibraryLoaded {
        req_id: u64,
        append: bool,
        items: Vec<MediaItem>,
        total: usize,
        error: Option<String>,
    },
    DetailLoaded {
        req_id: u64,
        detail: Option<MediaDetail>,
        tree: Option<SeriesTree>,
    },
    EpisodeDetailLoaded {
        req_id: u64,
        detail: Option<MediaDetail>,
    },
    SearchDone {
        req_id: u64,
        results: SearchResults,
    },
    ServerSaved {
        message: String,
        ok: bool,
    },
    LatencyDone(String),
    PlaybackQueueResolved {
        items: Vec<MediaItem>,
        current_item_id: String,
    },
    SeriesPlayQueueReady {
        episodes: Vec<MediaItem>,
        media_source_id: Option<String>,
        in_place: bool,
        session_id: Option<String>,
    },
    BackupRestored {
        settings: AppSettings,
        message: String,
    },
    CacheStatsUpdated {
        image: (usize, u64),
        data: (usize, u64),
        player_bytes: u64,
    },
    SyncStateChanged,
    FavoriteToggleFailed {
        item: MediaItem,
        revert_to: bool,
        message: String,
    },
    PlayedToggleFailed {
        server_id: String,
        item_id: String,
        revert_to: bool,
        message: String,
    },
    Toast(String),
}

pub struct BeaverAppView {
    pub services: AppServices,
    pub route: AppRoute,
    pub history_stack: Vec<AppRoute>,
    pub forward_stack: Vec<AppRoute>,
    pub servers: Vec<ServerConfig>,
    pub selected_server_id: Option<String>,
    pub server_menu_open: bool,
    pub server_menu_closed_at: Option<Instant>,
    pub server_gear_menu_open: bool,
    pub server_gear_sub_open: Option<&'static str>,
    pub server_action_menu_id: Option<String>,
    pub dropdown_motion: DropdownMotion,
    pub switch_motion: SwitchMotion,
    pub active_server_modal: Option<ServerModal>,
    pub server_last_watched: HashMap<String, String>,
    pub item_last_watched: HashMap<(String, String), String>,
    pub server_media_counts: HashMap<String, (usize, usize)>,
    pub modal_history_items: Vec<beaver_storage::LocalPlayHistory>,

    // 首页态
    pub home_feed: Arc<HomeFeed>,
    pub home_loading: bool,
    pub banner_index: usize,
    banner_last_switch: Instant,
    row_scroll_handles: HashMap<String, ScrollHandle>,
    pub smooth_scroll: SmoothScrollManager,
    pub hero_motion: HeroMotion,

    // 聚合页态（按服务器分组：继续播放 / 收藏 / 媒体库）
    pub aggregate_feed: Arc<AggregateFeed>,
    pub aggregate_loading: bool,
    pub aggregate_tab: AggregateTab,
    pub aggregate_sort_open: bool,
    pub aggregate_sort_closed_at: Option<Instant>,
    pub aggregate_hidden_servers: HashSet<String>,
    aggregate_req_id: u64,

    // 收藏态
    pub favorite_items: Arc<Vec<MediaItem>>,
    pub favorite_warnings: Vec<String>,
    pub favorites_loading: bool,
    favorites_loaded_server_id: Option<String>,
    favorites_requested_server_id: Option<String>,
    favorites_loaded_once: bool,
    pub favorite_category_filter: Option<FavoriteCategory>,
    pub favorites_scroll_handle: UniformListScrollHandle,

    // 媒体库态
    pub library_query: ItemQuery,
    pub library_items: Arc<Vec<MediaItem>>,
    pub library_total: usize,
    pub library_loading: bool,
    pub library_scroll_handle: UniformListScrollHandle,
    last_image_gen: u64,

    // 详情页态
    pub detail_data: Option<MediaDetail>,
    pub detail_series_tree: Option<SeriesTree>,
    pub detail_loading: bool,
    /// 详情页当前选中的剧集 ID（点击卡片选中，顶部播放按钮播放该集）
    pub selected_episode_id: Option<String>,
    /// 当前选中剧集的独立片源/音轨/字幕/章节详情（静默拉取，不闪烁）
    pub selected_episode_detail: Option<MediaDetail>,
    selected_episode_req_id: u64,
    pub selected_source_idx: usize,
    pub selected_season_num: Option<i32>,
    /// 详情页预选音轨流 index（None 表示自动使用默认音轨）
    pub selected_audio_stream_idx: Option<i32>,
    /// 详情页预选字幕流 index（None 表示默认字幕；Some(-1) 表示关闭字幕）
    pub selected_subtitle_stream_idx: Option<i32>,
    /// 详情页预选次字幕流 index（None / Some(-1) 表示关闭次字幕）
    pub selected_secondary_subtitle_stream_idx: Option<i32>,
    /// 详情页当前展开的片源下拉菜单（"version" | "audio" | "subtitle" | "sub2"）
    pub open_detail_dropdown: Option<&'static str>,
    /// 详情页下拉菜单最近收起时间（80ms 防抖，防止按下收起抬起又展开）
    pub detail_dropdown_closed_at: Option<(&'static str, Instant)>,

    // 搜索页态
    pub search_input: Entity<InputState>,
    pub search_results: SearchResults,
    pub search_loading: bool,
    /// 是否启用跨服聚合搜索（默认 `false` 仅检索当前影视库/服务器）
    pub search_aggregate: bool,
    /// 搜索页选中的结果类型筛选（默认电影+剧）
    pub search_filter_kinds: Vec<MediaKind>,
    search_req_id: u64,
    last_search_edit: Option<Instant>,
    search_dirty: bool,

    // 服务器配置页态
    pub srv_form_kind: ProviderKind,
    pub srv_form_proxy: ProxyMode,
    pub srv_name_input: Entity<InputState>,
    pub srv_url_input: Entity<InputState>,
    pub srv_port_input: Entity<InputState>,
    pub srv_path_input: Entity<InputState>,
    pub srv_user_input: Entity<InputState>,
    pub srv_pass_input: Entity<InputState>,
    pub srv_proxy_input: Entity<InputState>,
    pub route_label_input: Entity<InputState>,
    pub route_url_input: Entity<InputState>,
    pub srv_connecting: bool,
    pub srv_status_msg: Option<String>,
    pub editing_proxy_server_id: Option<String>,
    pub edit_proxy_input: Entity<InputState>,
    pub image_cache_budget_mb: u64,
    pub cache_stats: (usize, u64),
    pub data_cache_stats: (usize, u64),
    pub player_cache_bytes: u64,
    home_feed_cache_key: Option<String>,
    pub cache_max_mb_slider: Entity<SliderState>,
    pub cache_max_secs_slider: Entity<SliderState>,
    pub disk_cache_gb_slider: Entity<SliderState>,
    pub sub_font_size_slider: Entity<SliderState>,
    pub sub_pos_slider: Entity<SliderState>,
    pub sub_border_size_slider: Entity<SliderState>,
    pub sub_shadow_offset_slider: Entity<SliderState>,
    pub sub_scale_slider: Entity<SliderState>,
    pub subtitle_sliders_dirty: bool,
    pub installed_fonts: Option<Vec<String>>,
    last_player_active: bool,
    // 双栏设置中心状态
    pub app_settings: AppSettings,
    pub settings_tab: SettingsTab,
    pub open_setting_dropdown: Option<&'static str>,
    pub setting_dropdown_closed_at: Option<(&'static str, Instant)>,
    pub expanded_setting_disclosure: Option<&'static str>,
    pub recommend_filter_input: Entity<InputState>,
    pub preferred_version_input: Entity<InputState>,
    pub danmu_api_input: Entity<InputState>,
    pub dandan_appid_input: Entity<InputState>,
    pub dandan_secret_input: Entity<InputState>,
    pub danmaku_block_input: Entity<InputState>,
    pub available_d3d11_gpus: Vec<String>,
    pub main_hidden_for_player: bool,
    trickplay_sheet_cache: Arc<Mutex<VecDeque<(String, u32, Arc<image::DynamicImage>)>>>,
    // M3 外调播放器、加密备份 / WebDAV 与第三方同步表单态
    pub ext_mpv_input: Entity<InputState>,
    pub ext_potplayer_input: Entity<InputState>,
    pub backup_pass_input: Entity<InputState>,
    pub webdav_url_input: Entity<InputState>,
    pub webdav_user_input: Entity<InputState>,
    pub webdav_pass_input: Entity<InputState>,
    pub sync_token_input: Entity<InputState>,
    pub sync_apikey_input: Entity<InputState>,
    pub sync_endpoint_input: Entity<InputState>,
    pub sync_accounts: Vec<SyncAccount>,
    pub sync_outbox_count: usize,
    last_sync_flush: Instant,
    // M4 系统托盘与更新/诊断状态
    pub main_hwnd: isize,
    tray_icon: Option<SystemTrayIcon>,
    tray_rx: Option<std::sync::mpsc::Receiver<TrayAction>>,
    pub update_status_msg: Option<String>,

    // 播放器联播队列与下一集预加载缓存
    pub playback_queue: Vec<MediaItem>,
    pub playback_queue_idx: usize,
    pub active_playback_quality: PlaybackQuality,
    pub active_media_source_id: Option<String>,
    pub preloaded_next: Arc<Mutex<Option<(String, PlaybackInfo)>>>,

    // 播放管线快捷状态（与 app_settings 同步）
    pub hdr_mode: HdrMode,
    pub video_backend: VideoBackend,
    pub anime4k_preset: Anime4kPreset,

    toast_msg: Option<(String, Instant)>,
    refresh_spin_started_at: Instant,
    refresh_spin_until: Option<Instant>,
    pub page_transition: PageTransition,
    pub home_feed_is_aggregate: bool,
    home_loaded_server_id: Option<String>,
    home_requested_server_id: Option<String>,
    aggregate_loaded_once: bool,
    home_req_id: u64,
    favorites_req_id: u64,
    library_req_id: u64,
    detail_req_id: u64,

    inbox: Arc<Mutex<Vec<AsyncEvent>>>,
    _subscriptions: Vec<Subscription>,
    _poller: Task<()>,
}

impl BeaverAppView {
    pub fn new(
        services: AppServices,
        main_hwnd: isize,
        initial_deep_link: Option<BeaverDeepLink>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let servers = services.server_store.list_servers().unwrap_or_default();
        let selected_server_id = servers
            .iter()
            .find(|s| s.enabled)
            .or_else(|| servers.first())
            .map(|s| s.id.clone());
        let app_settings = AppServices::load_initial_settings(&services.settings_store);
        let cache_stats = services.image_cache.total_size_bytes().unwrap_or((0, 0));
        let data_cache_stats = services.data_cache.total_size_bytes().unwrap_or((0, 0));
        let player_cache_bytes = 0;
        let cache_max_mb_slider = cx.new(|_| {
            SliderState::new()
                .min(50.0)
                .max(2048.0)
                .step(50.0)
                .default_value(app_settings.player_cache_max_mb.clamp(50, 2048) as f32)
        });
        let cache_max_secs_slider = cx.new(|_| {
            SliderState::new()
                .min(30.0)
                .max(1800.0)
                .step(30.0)
                .default_value(app_settings.player_cache_max_secs.clamp(30, 1800) as f32)
        });
        let disk_cache_gb_slider = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(32.0)
                .step(1.0)
                .default_value(app_settings.player_disk_cache_gb.clamp(0, 32) as f32)
        });
        let init_sub = app_settings.active_subtitle_preset().normalized();
        let sub_font_size_slider = cx.new(|_| {
            SliderState::new()
                .min(16.0)
                .max(100.0)
                .step(1.0)
                .default_value(init_sub.font_size as f32)
        });
        let sub_pos_slider = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(150.0)
                .step(1.0)
                .default_value(init_sub.pos as f32)
        });
        let sub_border_size_slider = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(10.0)
                .step(1.0)
                .default_value(init_sub.border_size as f32)
        });
        let sub_shadow_offset_slider = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(10.0)
                .step(1.0)
                .default_value(init_sub.shadow_offset as f32)
        });
        let sub_scale_slider = cx.new(|_| {
            SliderState::new()
                .min(50.0)
                .max(250.0)
                .step(10.0)
                .default_value(init_sub.scale_pct.clamp(50, 250) as f32)
        });

        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("搜索电影、剧集或关键词（支持中文 IME）")
        });
        let srv_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("选填（自动获取）"));
        let srv_url_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("例：https://emby.hills.com"));
        let srv_port_input = cx.new(|cx| InputState::new(window, cx).placeholder("选填"));
        let srv_path_input = cx.new(|cx| InputState::new(window, cx).placeholder("选填"));
        let srv_user_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("必填（API Key 可留空）"));
        let srv_pass_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("选填");
            st.set_masked(true, window, cx);
            st
        });
        let srv_proxy_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("http://127.0.0.1:7897"));
        let edit_proxy_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("http://127.0.0.1:7897 或 socks5://..."));
        let initial_filters = app_settings.daily_recommend_filters.clone();
        let recommend_filter_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx)
                .placeholder("输入需过滤的分级或类型词，如：R, 恐怖, 惊悚");
            if !initial_filters.is_empty() {
                st.set_value(initial_filters, window, cx);
            }
            st
        });
        let initial_ver_rules = app_settings.preferred_version_rules.clone();
        let preferred_version_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx)
                .placeholder("如：2160p, HEVC, /dv.*hdr/（换行或逗号分隔）");
            if !initial_ver_rules.is_empty() {
                st.set_value(initial_ver_rules, window, cx);
            }
            st
        });
        let available_d3d11_gpus = list_d3d11_gpu_adapters();
        let initial_danmu_api = app_settings.custom_danmu_api_url.clone();
        let danmu_api_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx)
                .placeholder("可选：自定义 danmu_api 地址，如 https://danmu.example.com");
            if !initial_danmu_api.is_empty() {
                st.set_value(initial_danmu_api, window, cx);
            }
            st
        });
        let initial_ddp_app_id = app_settings.dandanplay_app_id.clone();
        let dandan_appid_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("弹弹play 开放平台 AppId");
            if !initial_ddp_app_id.is_empty() {
                st.set_value(initial_ddp_app_id, window, cx);
            }
            st
        });
        let initial_ddp_secret = services
            .sync_store
            .get_dandanplay_secret()
            .unwrap_or_default();
        let dandan_secret_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx)
                .placeholder("弹弹play 开放平台 AppSecret（本地加密保存）");
            st.set_masked(true, window, cx);
            if !initial_ddp_secret.is_empty() {
                st.set_value(initial_ddp_secret, window, cx);
            }
            st
        });
        let initial_dm_blocks = app_settings.danmaku_block_keywords.clone();
        let danmaku_block_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx)
                .placeholder("输入屏蔽关键词或正则，使用逗号或换行分隔");
            if !initial_dm_blocks.is_empty() {
                st.set_value(initial_dm_blocks, window, cx);
            }
            st
        });
        let init_mpv = app_settings.external_mpv_path.clone();
        let ext_mpv_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx)
                .placeholder("留空自动探测 PATH，或填 D:\\mpv\\mpv.exe");
            if !init_mpv.is_empty() {
                st.set_value(init_mpv, window, cx);
            }
            st
        });
        let init_pot = app_settings.external_potplayer_path.clone();
        let ext_potplayer_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx)
                .placeholder("留空自动探测默认安装目录 PotPlayerMini64.exe");
            if !init_pot.is_empty() {
                st.set_value(init_pot, window, cx);
            }
            st
        });
        let backup_pass_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("设置加密备份主密码（导出与还原共用）")
        });
        let init_dav_url = app_settings.webdav_url.clone();
        let webdav_url_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx)
                .placeholder("https://dav.jianguoyun.com/dav/beaver");
            if !init_dav_url.is_empty() {
                st.set_value(init_dav_url, window, cx);
            }
            st
        });
        let init_dav_user = app_settings.webdav_username.clone();
        let webdav_user_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("WebDAV 用户名 / 邮箱");
            if !init_dav_user.is_empty() {
                st.set_value(init_dav_user, window, cx);
            }
            st
        });
        let init_dav_pass = services.sync_store.get_webdav_password().unwrap_or_default();
        let webdav_pass_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("WebDAV 应用密码（本地加密保存）");
            if !init_dav_pass.is_empty() {
                st.set_value(init_dav_pass, window, cx);
            }
            st
        });
        let sync_token_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Access Token (Bearer)")
        });
        let sync_apikey_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("可选：Client ID / API Key")
        });
        let sync_endpoint_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("可选：自定义 API 地址（留空使用官方）")
        });
        let sync_accounts = services.sync_store.list_accounts().unwrap_or_default();
        let sync_outbox_count = services.sync_store.count_outbox().unwrap_or(0);
        let (tray_icon, tray_rx) = if app_settings.enable_system_tray {
            match SystemTrayIcon::spawn("Beaver - 影院媒体客户端") {
                Ok((icon, rx)) => (Some(icon), Some(rx)),
                Err(e) => {
                    warn!("初始化系统托盘失败: {e}");
                    (None, None)
                }
            }
        } else {
            (None, None)
        };
        let route_label_input = cx.new(|cx| InputState::new(window, cx).placeholder("线路备注"));
        let route_url_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("备用地址 https://..."));

        let subscriptions = vec![
            cx.subscribe_in(
                &search_input,
                window,
                |this, _, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change) {
                        this.last_search_edit = Some(Instant::now());
                        this.search_dirty = true;
                        cx.notify();
                    }
                },
            ),
            cx.subscribe(&cache_max_mb_slider, |this, _, ev: &SliderEvent, cx| {
                match ev {
                    SliderEvent::Change(val) => {
                        this.app_settings.player_cache_max_mb =
                            (val.end().round().max(50.0) as u64).clamp(50, 2048);
                        cx.notify();
                    }
                    SliderEvent::Release(val) => {
                        this.app_settings.player_cache_max_mb =
                            (val.end().round().max(50.0) as u64).clamp(50, 2048);
                        this.save_app_settings(None, cx);
                    }
                }
            }),
            cx.subscribe(&cache_max_secs_slider, |this, _, ev: &SliderEvent, cx| {
                match ev {
                    SliderEvent::Change(val) => {
                        this.app_settings.player_cache_max_secs =
                            (val.end().round().max(30.0) as u64).clamp(30, 1800);
                        cx.notify();
                    }
                    SliderEvent::Release(val) => {
                        this.app_settings.player_cache_max_secs =
                            (val.end().round().max(30.0) as u64).clamp(30, 1800);
                        this.save_app_settings(None, cx);
                    }
                }
            }),
            cx.subscribe(&disk_cache_gb_slider, |this, _, ev: &SliderEvent, cx| {
                match ev {
                    SliderEvent::Change(val) => {
                        let gb = (val.end().round().max(0.0) as u64).clamp(0, 32);
                        this.app_settings.player_disk_cache_gb = gb;
                        this.app_settings.disk_cache_mb = gb * 1024;
                        cx.notify();
                    }
                    SliderEvent::Release(val) => {
                        let gb = (val.end().round().max(0.0) as u64).clamp(0, 32);
                        this.app_settings.player_disk_cache_gb = gb;
                        this.app_settings.disk_cache_mb = gb * 1024;
                        this.save_app_settings(None, cx);
                    }
                }
            }),
            cx.subscribe(&sub_font_size_slider, |this, _, ev: &SliderEvent, cx| match ev {
                SliderEvent::Change(val) => {
                    this.app_settings.active_subtitle_preset_mut().font_size =
                        (val.end().round() as u32).clamp(16, 100);
                    cx.notify();
                }
                SliderEvent::Release(val) => {
                    this.app_settings.active_subtitle_preset_mut().font_size =
                        (val.end().round() as u32).clamp(16, 100);
                    this.save_app_settings(None, cx);
                }
            }),
            cx.subscribe(&sub_pos_slider, |this, _, ev: &SliderEvent, cx| match ev {
                SliderEvent::Change(val) => {
                    this.app_settings.active_subtitle_preset_mut().pos =
                        (val.end().round() as u32).clamp(0, 150);
                    cx.notify();
                }
                SliderEvent::Release(val) => {
                    this.app_settings.active_subtitle_preset_mut().pos =
                        (val.end().round() as u32).clamp(0, 150);
                    this.save_app_settings(None, cx);
                }
            }),
            cx.subscribe(&sub_border_size_slider, |this, _, ev: &SliderEvent, cx| match ev {
                SliderEvent::Change(val) => {
                    this.app_settings.active_subtitle_preset_mut().border_size =
                        (val.end().round() as u32).clamp(0, 10);
                    cx.notify();
                }
                SliderEvent::Release(val) => {
                    this.app_settings.active_subtitle_preset_mut().border_size =
                        (val.end().round() as u32).clamp(0, 10);
                    this.save_app_settings(None, cx);
                }
            }),
            cx.subscribe(&sub_shadow_offset_slider, |this, _, ev: &SliderEvent, cx| match ev {
                SliderEvent::Change(val) => {
                    this.app_settings.active_subtitle_preset_mut().shadow_offset =
                        (val.end().round() as u32).clamp(0, 10);
                    cx.notify();
                }
                SliderEvent::Release(val) => {
                    this.app_settings.active_subtitle_preset_mut().shadow_offset =
                        (val.end().round() as u32).clamp(0, 10);
                    this.save_app_settings(None, cx);
                }
            }),
            cx.subscribe(&sub_scale_slider, |this, _, ev: &SliderEvent, cx| match ev {
                SliderEvent::Change(val) => {
                    this.app_settings.active_subtitle_preset_mut().scale_pct =
                        (val.end().round() as u32).clamp(50, 250);
                    cx.notify();
                }
                SliderEvent::Release(val) => {
                    this.app_settings.active_subtitle_preset_mut().scale_pct =
                        (val.end().round() as u32).clamp(50, 250);
                    this.save_app_settings(None, cx);
                }
            }),
        ];

        let inbox = Arc::new(Mutex::new(Vec::new()));

        let poller = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let res = this.update(cx, |this, cx| {
                    let mut dirty = this.drain_inbox(cx);
                    let actions = this.services.supervisor.drain_actions();
                    if !actions.is_empty() {
                        dirty = true;
                    }
                    for action in actions {
                        match action {
                            SupervisorAction::EpisodeDelta(delta) => {
                                this.switch_episode_in_player(delta, cx);
                            }
                            SupervisorAction::EpisodeIndex(idx) => {
                                this.switch_episode_to_index(idx, cx);
                            }
                            SupervisorAction::SwitchRoute {
                                route_id,
                                resume_position_sec,
                            } => {
                                this.switch_route_in_player(route_id, resume_position_sec, cx);
                            }
                            SupervisorAction::SwitchQuality {
                                quality,
                                resume_position_sec,
                            } => {
                                this.switch_quality_in_player(quality, resume_position_sec, cx);
                            }
                            SupervisorAction::PreloadNext => {
                                this.preload_next_episode();
                            }
                            SupervisorAction::SearchOnlineSubtitles { query, lang } => {
                                this.handle_search_online_subtitles(query, lang);
                            }
                            SupervisorAction::DownloadOnlineSubtitle(item) => {
                                this.handle_download_online_subtitle(item);
                            }
                            SupervisorAction::FetchDanmaku {
                                keyword,
                                episode_num,
                            } => {
                                this.fetch_danmaku_for_player(keyword, episode_num);
                            }
                            SupervisorAction::PlayerStarted => {
                                if this.app_settings.hide_main_on_play && this.main_hwnd != 0 {
                                    hide_window_native(this.main_hwnd);
                                    this.main_hidden_for_player = true;
                                }
                            }
                            SupervisorAction::PlayerExited => {
                                if this.main_hidden_for_player && this.main_hwnd != 0 {
                                    show_window_native(this.main_hwnd);
                                    this.main_hidden_for_player = false;
                                }
                            }
                            SupervisorAction::ScaleModeChanged(mode) => {
                                if this.app_settings.remember_scale_mode {
                                    this.app_settings.last_scale_mode = mode;
                                    this.save_app_settings(None, cx);
                                }
                            }
                            SupervisorAction::SubtitleSettingsChanged {
                                active_preset,
                                presets,
                            } => {
                                this.app_settings.subtitle_active_preset = active_preset.min(1);
                                this.app_settings.subtitle_presets = [
                                    presets[0].normalized(),
                                    presets[1].normalized(),
                                ];
                                let active = this.app_settings.active_subtitle_preset().clone();
                                this.app_settings.protect_ass_effects =
                                    active.ass_override == SubAssOverride::No;
                                this.subtitle_sliders_dirty = true;
                                this.save_app_settings(None, cx);
                            }
                            SupervisorAction::RequestTrickplayThumb { thumb_index } => {
                                this.handle_trickplay_thumb_request(thumb_index);
                            }
                        }
                    }
                    // 300ms 防抖触发全局搜索
                    if this.search_dirty
                        && let Some(t) = this.last_search_edit
                        && t.elapsed() >= Duration::from_millis(300)
                    {
                        this.search_dirty = false;
                        this.run_search_now(cx);
                        dirty = true;
                    }
                    // 7s Hero 封面自动轮播（仅在首页、Hero 可见且非拖拽状态，滑离顶部后暂停避免离屏掉帧）
                    if this.app_settings.auto_rotate_hero
                        && matches!(this.route, AppRoute::Home)
                        && !this.hero_motion.is_dragging()
                        && this.banner_last_switch.elapsed() >= Duration::from_secs(7)
                    {
                        let count = this.hero_banner_count();
                        if count > 1 && this.active_page_scroll_y() < 420.0 {
                            let next = (this.banner_index + 1) % count;
                            this.switch_banner_to(next, 1, cx);
                            dirty = true;
                        } else {
                            this.banner_last_switch = Instant::now();
                        }
                    }
                    if let Some((_, ts)) = &this.toast_msg
                        && ts.elapsed() >= Duration::from_secs(4)
                    {
                        this.toast_msg = None;
                        dirty = true;
                    }
                    // 非阻塞消费 Windows 系统托盘菜单事件
                    let mut tray_actions = Vec::new();
                    if let Some(rx) = &this.tray_rx {
                        while let Ok(act) = rx.try_recv() {
                            tray_actions.push(act);
                        }
                    }
                    if !tray_actions.is_empty() {
                        dirty = true;
                    }
                    for act in tray_actions {
                        match act {
                            TrayAction::ShowMainWindow => {
                                restore_and_focus_window(this.main_hwnd);
                            }
                            TrayAction::OpenSettings => {
                                restore_and_focus_window(this.main_hwnd);
                                this.navigate(AppRoute::Servers, cx);
                            }
                            TrayAction::Quit => {
                                this.tray_icon = None;
                                this.tray_rx = None;
                                cx.quit();
                                return;
                            }
                        }
                    }
                    // 检测播放器退出/停止，自动刷新磁盘缓存占用统计
                    let player_active = {
                        let st = this.services.supervisor.state.lock().unwrap();
                        matches!(
                            st.status,
                            PlayerSessionStatus::Launching | PlayerSessionStatus::Connected
                        )
                    };
                    if this.last_player_active && !player_active {
                        this.refresh_cache_stats();
                        this.refresh_server_panel_metadata();
                        dirty = true;
                    }
                    this.last_player_active = player_active;

                    // 图片异步磁盘探测 / 下载 / 预处理有新完成时按需刷新界面
                    let img_gen = this.services.image_loader.completed_generation();
                    if img_gen != this.last_image_gen {
                        this.last_image_gen = img_gen;
                        dirty = true;
                    }

                    // 每 30 秒在后台线程静默检查并重试到期离线同步队列（不在 UI 线程同步查 SQLite）
                    if this.last_sync_flush.elapsed() >= Duration::from_secs(30) {
                        this.last_sync_flush = Instant::now();
                        let sync_store = this.services.sync_store.clone();
                        let svc = this.services.sync_service.clone();
                        let inbox = Arc::clone(&this.inbox);
                        this.services.runtime.spawn(async move {
                            let count = tokio::task::spawn_blocking(move || {
                                sync_store.count_outbox().unwrap_or(0)
                            })
                            .await
                            .unwrap_or(0);
                            if count > 0 {
                                let (sent, _) = svc.flush_outbox().await;
                                if sent > 0
                                    && let Ok(mut q) = inbox.lock()
                                {
                                    q.push(AsyncEvent::SyncStateChanged);
                                }
                            }
                        });
                    }
                    if dirty {
                        cx.notify();
                    }
                });
                if res.is_err() {
                    break;
                }
            }
        });

        let server_last_watched = services
            .history_store
            .last_watched_by_server()
            .unwrap_or_default();
        let item_last_watched = services
            .history_store
            .last_watched_by_item()
            .unwrap_or_default();
        let mut view = Self {
            services,
            route: AppRoute::Home,
            history_stack: Vec::new(),
            forward_stack: Vec::new(),
            servers,
            selected_server_id,
            server_menu_open: false,
            server_menu_closed_at: None,
            server_gear_menu_open: false,
            server_gear_sub_open: None,
            server_action_menu_id: None,
            dropdown_motion: DropdownMotion::new(),
            switch_motion: SwitchMotion::new(),
            active_server_modal: None,
            server_last_watched,
            item_last_watched,
            server_media_counts: HashMap::new(),
            modal_history_items: Vec::new(),
            home_feed: Arc::new(HomeFeed::default()),
            home_loading: false,
            banner_index: 0,
            banner_last_switch: Instant::now(),
            row_scroll_handles: HashMap::new(),
            smooth_scroll: SmoothScrollManager::new(),
            hero_motion: HeroMotion::new(),
            aggregate_feed: Arc::new(AggregateFeed::default()),
            aggregate_loading: false,
            aggregate_tab: AggregateTab::default(),
            aggregate_sort_open: false,
            aggregate_sort_closed_at: None,
            aggregate_hidden_servers: HashSet::new(),
            aggregate_req_id: 0,
            favorite_items: Arc::new(Vec::new()),
            favorite_warnings: Vec::new(),
            favorites_loading: false,
            favorites_loaded_server_id: None,
            favorites_requested_server_id: None,
            favorites_loaded_once: false,
            favorite_category_filter: None,
            favorites_scroll_handle: UniformListScrollHandle::new(),
            library_query: ItemQuery::default(),
            library_items: Arc::new(Vec::new()),
            library_total: 0,
            library_loading: false,
            library_scroll_handle: UniformListScrollHandle::new(),
            last_image_gen: 0,
            detail_data: None,
            detail_series_tree: None,
            detail_loading: false,
            selected_episode_id: None,
            selected_episode_detail: None,
            selected_episode_req_id: 0,
            selected_source_idx: 0,
            selected_season_num: None,
            selected_audio_stream_idx: None,
            selected_subtitle_stream_idx: None,
            selected_secondary_subtitle_stream_idx: None,
            open_detail_dropdown: None,
            detail_dropdown_closed_at: None,
            search_input,
            search_results: SearchResults::default(),
            search_loading: false,
            search_aggregate: false,
            search_filter_kinds: vec![MediaKind::Movie, MediaKind::Series],
            search_req_id: 0,
            last_search_edit: None,
            search_dirty: false,
            srv_form_kind: ProviderKind::Emby,
            srv_form_proxy: ProxyMode::System,
            srv_name_input,
            srv_url_input,
            srv_port_input,
            srv_path_input,
            srv_user_input,
            srv_pass_input,
            srv_proxy_input,
            route_label_input,
            route_url_input,
            srv_connecting: false,
            srv_status_msg: None,
            editing_proxy_server_id: None,
            edit_proxy_input,
            image_cache_budget_mb: app_settings.image_cache_budget_mb,
            cache_stats,
            data_cache_stats,
            player_cache_bytes,
            home_feed_cache_key: None,
            cache_max_mb_slider,
            cache_max_secs_slider,
            disk_cache_gb_slider,
            sub_font_size_slider,
            sub_pos_slider,
            sub_border_size_slider,
            sub_shadow_offset_slider,
            sub_scale_slider,
            subtitle_sliders_dirty: false,
            installed_fonts: None,
            last_player_active: false,
            settings_tab: SettingsTab::Library,
            open_setting_dropdown: None,
            setting_dropdown_closed_at: None,
            expanded_setting_disclosure: None,
            recommend_filter_input,
            preferred_version_input,
            danmu_api_input,
            dandan_appid_input,
            dandan_secret_input,
            danmaku_block_input,
            available_d3d11_gpus,
            main_hidden_for_player: false,
            trickplay_sheet_cache: Arc::new(Mutex::new(VecDeque::new())),
            ext_mpv_input,
            ext_potplayer_input,
            backup_pass_input,
            webdav_url_input,
            webdav_user_input,
            webdav_pass_input,
            sync_token_input,
            sync_apikey_input,
            sync_endpoint_input,
            sync_accounts,
            sync_outbox_count,
            last_sync_flush: Instant::now(),
            refresh_spin_started_at: Instant::now(),
            refresh_spin_until: None,
            page_transition: PageTransition::new(),
            home_feed_is_aggregate: false,
            home_loaded_server_id: None,
            home_requested_server_id: None,
            aggregate_loaded_once: false,
            home_req_id: 0,
            favorites_req_id: 0,
            library_req_id: 0,
            detail_req_id: 0,
            main_hwnd,
            tray_icon,
            tray_rx,
            update_status_msg: None,
            playback_queue: Vec::new(),
            playback_queue_idx: 0,
            active_playback_quality: app_settings.default_playback_quality,
            active_media_source_id: None,
            preloaded_next: Arc::new(Mutex::new(None)),
            hdr_mode: app_settings.hdr_mode,
            video_backend: app_settings.video_backend,
            anime4k_preset: app_settings.anime4k_preset,
            app_settings,
            toast_msg: None,
            inbox,
            _subscriptions: subscriptions,
            _poller: poller,
        };

        if !view.servers.is_empty() {
            view.refresh_home(cx);
        }
        view.refresh_cache_stats();
        // 处理 beaver:// 启动深链路由
        if let Some(dl) = initial_deep_link {
            view.handle_deep_link(dl, window, cx);
        }
        // 启动后台静默运行独立缓存清理器维护流式缓存配额（设为 0 GB 时传入 0 顺带清理异常退出遗留文件）
        let max_disk_mb = view.app_settings.player_disk_cache_gb.saturating_mul(1024);
        let cleaner_dir = view.app_settings.effective_player_cache_dir();
        let _ = std::thread::Builder::new()
            .name("beaver-cache-clean-spawn".into())
            .spawn(move || {
                if let Ok(exe) = std::env::current_exe()
                    && let Some(dir) = exe.parent()
                {
                    let cleaner = dir.join("beaver-cache-cleaner.exe");
                    if cleaner.exists() {
                        use std::os::windows::process::CommandExt;
                        let mut cmd = std::process::Command::new(cleaner);
                        cmd.arg("--dir")
                            .arg(cleaner_dir)
                            .arg("--max-mb")
                            .arg(max_disk_mb.to_string())
                            .creation_flags(0x0800_0000);
                        let _ = cmd.status();
                    }
                }
            });
        view
    }

    pub fn scroll_handle_for(&mut self, key: &str) -> ScrollHandle {
        self.row_scroll_handles
            .entry(key.to_string())
            .or_default()
            .clone()
    }

    pub fn reset_banner_timer(&mut self) {
        self.banner_last_switch = Instant::now();
    }

    pub fn hero_banner_count(&self) -> usize {
        self.home_feed.banners.len()
    }

    /// 触发带 HillsLite 视差淡入淡出动画的 Hero 封面切换
    pub fn switch_banner_to(&mut self, target_idx: usize, direction: i8, cx: &mut Context<Self>) {
        let count = self.hero_banner_count();
        if count <= 1 {
            self.banner_index = 0;
            self.banner_last_switch = Instant::now();
            return;
        }
        let from = self.banner_index % count;
        let to = target_idx % count;
        if from != to {
            self.hero_motion
                .start_transition(from, to, direction, false, 0.0, Instant::now());
            self.banner_index = to;
        }
        self.banner_last_switch = Instant::now();
        cx.notify();
    }

    #[allow(dead_code)]
    pub fn active_hero_item(&self) -> Option<MediaItem> {
        if !matches!(self.route, AppRoute::Home) {
            return None;
        }
        let count = self.home_feed.banners.len();
        if count == 0 {
            return None;
        }
        Some(self.home_feed.banners[self.banner_index % count].clone())
    }

    fn drain_inbox(&mut self, cx: &mut Context<Self>) -> bool {
        let events: Vec<AsyncEvent> = self
            .inbox
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        let had_events = !events.is_empty();
        for ev in events {
            match ev {
                AsyncEvent::HomeLoaded {
                    req_id,
                    aggregate_all,
                    server_id,
                    feed,
                } => {
                    if req_id != self.home_req_id {
                        continue;
                    }
                    let was_waiting = self.home_loading
                        && ((self.home_feed.banners.is_empty()
                            && self.home_feed.latest_by_library.is_empty())
                            || self.home_feed_is_aggregate != aggregate_all);
                    self.home_loading = false;
                    self.home_feed_is_aggregate = aggregate_all;
                    self.home_loaded_server_id = server_id;
                    if was_waiting {
                        self.banner_index = 0;
                        self.banner_last_switch = Instant::now();
                    } else if !feed.banners.is_empty() && self.banner_index >= feed.banners.len() {
                        self.banner_index = 0;
                    }
                    self.home_feed = Arc::new(feed);
                    if !aggregate_all
                        && let Some(ref sid) = self.selected_server_id
                        && !self.home_feed.libraries.is_empty()
                    {
                        let lib_cnt = self.home_feed.libraries.len();
                        let item_cnt: usize = self
                            .home_feed
                            .latest_by_library
                            .iter()
                            .map(|(_, items)| items.len())
                            .sum();
                        self.server_media_counts
                            .insert(sid.clone(), (lib_cnt, item_cnt));
                    }
                    if was_waiting && matches!(self.route, AppRoute::Home) {
                        self.page_transition
                            .trigger(PageTransitionKind::Reveal, Instant::now());
                    }
                }
                AsyncEvent::AggregateLoaded { req_id, feed } => {
                    if req_id != self.aggregate_req_id {
                        continue;
                    }
                    let was_waiting =
                        self.aggregate_loading && self.aggregate_feed.servers.is_empty();
                    self.aggregate_loading = false;
                    self.aggregate_loaded_once = true;
                    self.aggregate_feed = Arc::new(feed);
                    if was_waiting && matches!(self.route, AppRoute::Aggregate) {
                        self.page_transition
                            .trigger(PageTransitionKind::Reveal, Instant::now());
                    }
                }
                AsyncEvent::FavoritesLoaded {
                    req_id,
                    server_id,
                    items,
                    warnings,
                } => {
                    if req_id != self.favorites_req_id {
                        continue;
                    }
                    let was_waiting = self.favorites_loading && self.favorite_items.is_empty();
                    self.favorites_loading = false;
                    self.favorites_loaded_server_id = server_id;
                    self.favorites_loaded_once = true;
                    self.favorite_items = Arc::new(items);
                    self.favorite_warnings = warnings;
                    if was_waiting && matches!(self.route, AppRoute::Favorites) {
                        self.page_transition
                            .trigger(PageTransitionKind::Reveal, Instant::now());
                    }
                }
                AsyncEvent::LibraryLoaded {
                    req_id,
                    append,
                    items,
                    total,
                    error,
                } => {
                    if req_id != self.library_req_id {
                        continue;
                    }
                    let was_waiting = self.library_loading && !append && self.library_items.is_empty();
                    self.library_loading = false;
                    if let Some(err) = error {
                        self.show_toast(format!("加载媒体库失败: {err}"));
                    } else {
                        if append {
                            Arc::make_mut(&mut self.library_items).extend(items);
                        } else {
                            self.library_items = Arc::new(items);
                        }
                        self.library_total = total;
                    }
                    if was_waiting && matches!(self.route, AppRoute::Library { .. }) {
                        self.page_transition
                            .trigger(PageTransitionKind::Reveal, Instant::now());
                    }
                }
                AsyncEvent::DetailLoaded {
                    req_id,
                    detail,
                    tree,
                } => {
                    if req_id != self.detail_req_id {
                        continue;
                    }
                    let had_cached = self.detail_data.is_some();
                    self.detail_loading = false;
                    if let Some(d) = detail {
                        self.detail_data = Some(d);
                        self.detail_series_tree = tree;
                        self.init_default_selected_episode();
                        if had_cached {
                            if let Some(det) = self.active_media_detail()
                                && self.selected_source_idx >= det.media_sources.len()
                            {
                                self.selected_source_idx = 0;
                                self.apply_stream_language_prefs();
                            }
                        } else {
                            self.apply_detail_preferred_selections();
                            self.open_detail_dropdown = None;
                            self.detail_dropdown_closed_at = None;
                            if matches!(self.route, AppRoute::Detail { .. }) {
                                self.page_transition
                                    .trigger(PageTransitionKind::Reveal, Instant::now());
                            }
                        }
                    } else if !had_cached {
                        self.detail_data = None;
                        self.detail_series_tree = tree;
                        self.init_default_selected_episode();
                        self.open_detail_dropdown = None;
                        self.detail_dropdown_closed_at = None;
                    }
                }
                AsyncEvent::EpisodeDetailLoaded { req_id, detail } => {
                    if req_id != self.selected_episode_req_id {
                        continue;
                    }
                    self.selected_episode_detail = detail;
                    self.apply_detail_preferred_selections();
                }
                AsyncEvent::SearchDone { req_id, results } => {
                    if req_id != self.search_req_id {
                        continue;
                    }
                    self.search_loading = false;
                    self.search_results = results;
                }
                AsyncEvent::ServerSaved { message, ok } => {
                    self.srv_connecting = false;
                    self.srv_status_msg = Some(message.clone());
                    self.show_toast(message);
                    if ok {
                        let prev_ids: std::collections::HashSet<String> =
                            self.servers.iter().map(|s| s.id.clone()).collect();
                        self.servers = self.services.reload_providers();
                        let newest_id = self
                            .servers
                            .iter()
                            .find(|s| !prev_ids.contains(&s.id))
                            .map(|s| s.id.clone());
                        if let Some(id) = newest_id {
                            self.selected_server_id = Some(id);
                        } else if self.selected_server_id.is_none() {
                            self.selected_server_id = self.servers.first().map(|s| s.id.clone());
                        }
                        self.active_server_modal = None;
                        self.srv_status_msg = None;
                        self.home_loaded_server_id = None;
                        self.home_requested_server_id = None;
                        self.aggregate_loaded_once = false;
                        self.favorites_loaded_server_id = None;
                        self.favorites_requested_server_id = None;
                        self.favorites_loaded_once = false;
                        self.refresh_server_panel_metadata();
                        if matches!(self.route, AppRoute::Aggregate) {
                            self.refresh_aggregate(cx);
                        } else {
                            self.start_home_fetch(false);
                        }
                    }
                }
                AsyncEvent::LatencyDone(msg) => {
                    self.servers = self.services.reload_providers();
                    self.show_toast(msg);
                }
                AsyncEvent::PlaybackQueueResolved {
                    items,
                    current_item_id,
                } => {
                    if !items.is_empty() {
                        let idx = items
                            .iter()
                            .position(|ep| ep.id == current_item_id)
                            .unwrap_or(0);
                        self.playback_queue = items;
                        self.playback_queue_idx = idx;
                    }
                }
                AsyncEvent::SeriesPlayQueueReady {
                    episodes,
                    media_source_id,
                    in_place,
                    session_id,
                } => {
                    if let Some(ref sid) = session_id
                        && self.services.supervisor.current_session_id().as_deref()
                            != Some(sid.as_str())
                    {
                        continue;
                    }
                    let start_idx = episodes
                        .iter()
                        .position(|ep| !ep.played && ep.position_sec > 10.0)
                        .or_else(|| episodes.iter().position(|ep| !ep.played))
                        .unwrap_or(0);
                    self.playback_queue = episodes;
                    self.playback_queue_idx = start_idx;
                    self.dispatch_queue_item(media_source_id, in_place, None, cx);
                }
                AsyncEvent::BackupRestored { settings, message } => {
                    self.app_settings = settings;
                    self.subtitle_sliders_dirty = true;
                    self.services
                        .http_pool
                        .set_request_identity(self.app_settings.request_identity);
                    self.video_backend = self.app_settings.video_backend;
                    self.hdr_mode = self.app_settings.hdr_mode;
                    self.anime4k_preset = self.app_settings.anime4k_preset;
                    self.image_cache_budget_mb = self.app_settings.image_cache_budget_mb;
                    self.services.supervisor.set_sync_prefs(
                        self.app_settings.sync_auto_scrobble,
                        self.app_settings.sync_threshold_pct,
                    );
                    let _ = self
                        .services
                        .settings_store
                        .set_json("app_settings_v1", &self.app_settings);
                    self.servers = self.services.reload_providers();
                    self.show_toast(message);
                }
                AsyncEvent::CacheStatsUpdated {
                    image,
                    data,
                    player_bytes,
                } => {
                    self.cache_stats = image;
                    self.data_cache_stats = data;
                    self.player_cache_bytes = player_bytes;
                }
                AsyncEvent::SyncStateChanged => {
                    self.refresh_sync_state();
                }
                AsyncEvent::FavoriteToggleFailed {
                    item,
                    revert_to,
                    message,
                } => {
                    if let Some(d) = &mut self.detail_data
                        && d.item.id == item.id
                        && d.item.server_id == item.server_id
                    {
                        d.item.favorite = revert_to;
                    }
                    if let AppRoute::Detail { item: route_item } = &mut self.route
                        && route_item.id == item.id
                        && route_item.server_id == item.server_id
                    {
                        route_item.favorite = revert_to;
                    }
                    self.sync_local_favorite_item(&item, revert_to);
                    self.show_toast(message);
                }
                AsyncEvent::PlayedToggleFailed {
                    server_id,
                    item_id,
                    revert_to,
                    message,
                } => {
                    if let Some(d) = &mut self.detail_data
                        && d.item.id == item_id
                        && d.item.server_id == server_id
                    {
                        d.item.played = revert_to;
                    }
                    if let AppRoute::Detail { item: route_item } = &mut self.route
                        && route_item.id == item_id
                        && route_item.server_id == server_id
                    {
                        route_item.played = revert_to;
                    }
                    self.show_toast(message);
                }
                AsyncEvent::Toast(msg) => self.show_toast(msg),
            }
        }
        had_events
    }

    pub fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast_msg = Some((msg.into(), Instant::now()));
    }

    pub fn navigate(&mut self, route: AppRoute, cx: &mut Context<Self>) {
        self.close_server_menus();
        self.open_detail_dropdown = None;
        self.open_setting_dropdown = None;
        if self.route != route {
            let is_top_pair = matches!(
                self.route,
                AppRoute::Home | AppRoute::Aggregate | AppRoute::Library { .. } | AppRoute::Favorites
            ) && matches!(
                route,
                AppRoute::Home | AppRoute::Aggregate | AppRoute::Library { .. } | AppRoute::Favorites
            );
            let trans_kind = if is_top_pair {
                PageTransitionKind::FadeUp
            } else {
                PageTransitionKind::Forward
            };
            self.page_transition.trigger(trans_kind, Instant::now());

            if matches!(route, AppRoute::Home | AppRoute::Aggregate) {
                self.banner_last_switch = Instant::now();
            }
            if matches!(route, AppRoute::Servers) {
                self.refresh_cache_stats();
            }
            self.forward_stack.clear();
            self.history_stack.push(self.route.clone());
            self.route = route;
            cx.notify();
        }
    }

    /// 历史前进/后退跳转后按需补拉过期或空页面数据
    fn sync_route_after_history_jump(&mut self, cx: &mut Context<Self>) {
        match self.route.clone() {
            AppRoute::Home => {
                self.banner_last_switch = Instant::now();
                self.ensure_home_loaded(cx);
            }
            AppRoute::Aggregate => {
                self.ensure_aggregate_loaded(cx);
            }
            AppRoute::Favorites => {
                self.ensure_favorites_loaded(cx);
            }
            AppRoute::Servers => {
                self.refresh_cache_stats();
            }
            AppRoute::Detail { item } => {
                if self.detail_data.as_ref().map(|d| d.item.id.as_str()) != Some(item.id.as_str()) {
                    self.start_detail_fetch(&item);
                }
            }
            AppRoute::Library { .. } => {
                if self.library_items.is_empty() {
                    self.reload_current_library(false, cx);
                }
            }
            AppRoute::Search => {}
        }
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        self.close_server_menus();
        self.open_detail_dropdown = None;
        self.open_setting_dropdown = None;
        if let Some(prev) = self.history_stack.pop() {
            let cur = std::mem::replace(&mut self.route, prev);
            self.forward_stack.push(cur);
        } else if self.route != AppRoute::Home {
            let cur = std::mem::replace(&mut self.route, AppRoute::Home);
            self.forward_stack.push(cur);
        } else {
            return;
        }
        self.page_transition
            .trigger(PageTransitionKind::Backward, Instant::now());
        self.sync_route_after_history_jump(cx);
        cx.notify();
    }

    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        let Some(next) = self.forward_stack.pop() else {
            return;
        };
        self.close_server_menus();
        self.open_detail_dropdown = None;
        self.open_setting_dropdown = None;
        let cur = std::mem::replace(&mut self.route, next);
        self.history_stack.push(cur);
        self.page_transition
            .trigger(PageTransitionKind::Forward, Instant::now());
        self.sync_route_after_history_jump(cx);
        cx.notify();
    }

    /// 鼠标侧键「后退」：优先关闭浮层/菜单/下拉框，否则返回上一页
    pub fn handle_mouse_back(&mut self, cx: &mut Context<Self>) {
        if self.active_server_modal.is_some() {
            self.active_server_modal = None;
            self.srv_status_msg = None;
            cx.notify();
            return;
        }
        if self.server_menu_open {
            self.close_server_menus();
            cx.notify();
            return;
        }
        if self.aggregate_sort_open {
            self.aggregate_sort_open = false;
            self.dropdown_motion.clear("agg:sort");
            cx.notify();
            return;
        }
        if self.open_detail_dropdown.is_some() {
            self.open_detail_dropdown = None;
            self.dropdown_motion.clear_prefix("detail:");
            cx.notify();
            return;
        }
        if self.open_setting_dropdown.is_some() {
            self.open_setting_dropdown = None;
            self.dropdown_motion.clear_prefix("setting:");
            cx.notify();
            return;
        }
        self.go_back(cx);
    }

    /// 鼠标侧键「前进」：未打开模态弹窗时沿历史栈前进
    pub fn handle_mouse_forward(&mut self, cx: &mut Context<Self>) {
        if self.active_server_modal.is_none() {
            self.go_forward(cx);
        }
    }

    pub fn reload_servers_and_home(&mut self, cx: &mut Context<Self>) {
        self.servers = self.services.reload_providers();
        self.home_loaded_server_id = None;
        self.home_requested_server_id = None;
        self.aggregate_loaded_once = false;
        self.favorites_loaded_server_id = None;
        self.favorites_requested_server_id = None;
        self.favorites_loaded_once = false;
        if self.servers.is_empty() {
            self.selected_server_id = None;
            self.home_feed = Arc::new(HomeFeed::default());
            self.home_feed_cache_key = None;
            self.aggregate_feed = Arc::new(AggregateFeed::default());
        } else {
            let current_valid = self.selected_server_id.as_deref().is_some_and(|id| {
                self.servers.iter().any(|s| s.id == id && s.enabled)
            });
            if !current_valid {
                self.selected_server_id = self
                    .servers
                    .iter()
                    .find(|s| s.enabled)
                    .map(|s| s.id.clone());
            }
            if matches!(self.route, AppRoute::Aggregate) {
                self.refresh_aggregate(cx);
            } else {
                self.start_home_fetch(false);
            }
        }
        cx.notify();
    }

    /// 打开设置中心（传入 `Some(tab)` 可直达指定分类，`None` 保留上次浏览分类）
    pub fn open_settings(&mut self, tab: Option<SettingsTab>, cx: &mut Context<Self>) {
        if let Some(t) = tab {
            self.settings_tab = t;
        }
        self.open_setting_dropdown = None;
        self.expanded_setting_disclosure = None;
        self.refresh_cache_stats();
        self.navigate(AppRoute::Servers, cx);
    }

    /// 持久化统一设置模型 `AppSettings` 并同步运行时快捷字段
    pub fn save_app_settings(&mut self, toast: Option<&str>, cx: &mut Context<Self>) {
        self.services
            .http_pool
            .set_request_identity(self.app_settings.request_identity);
        self.video_backend = self.app_settings.video_backend;
        self.hdr_mode = self.app_settings.hdr_mode;
        self.anime4k_preset = self.app_settings.anime4k_preset;
        self.image_cache_budget_mb = self.app_settings.image_cache_budget_mb;
        self.services.supervisor.set_sync_prefs(
            self.app_settings.sync_auto_scrobble,
            self.app_settings.sync_threshold_pct,
        );
        // 实时启停系统托盘图标
        if self.app_settings.enable_system_tray && self.tray_icon.is_none() {
            if let Ok((icon, rx)) = SystemTrayIcon::spawn("Beaver - 影院媒体客户端") {
                self.tray_icon = Some(icon);
                self.tray_rx = Some(rx);
            }
        } else if !self.app_settings.enable_system_tray && self.tray_icon.is_some() {
            self.tray_icon = None;
            self.tray_rx = None;
        }

        let res_v1 = self
            .services
            .settings_store
            .set_json("app_settings_v1", &self.app_settings);
        let _ = self
            .services
            .settings_store
            .set_json("playback_prefs", &self.app_settings.to_playback_prefs());
        self.services
            .image_loader
            .set_ttl_days(self.app_settings.image_cache_ttl_days);

        if let Err(e) = res_v1 {
            self.show_toast(format!("保存设置失败: {e}"));
        } else {
            let budget_bytes = self.image_cache_budget_mb.max(64) * 1024 * 1024;
            let img_ttl_days = self.app_settings.image_cache_ttl_days;
            let data_ttl_days = self.app_settings.data_cache_ttl_days;
            let img_cache = Arc::clone(&self.services.image_cache);
            let data_cache = Arc::clone(&self.services.data_cache);
            let img_loader = self.services.image_loader.clone();
            let player_dir = self.app_settings.effective_player_cache_dir();
            let inbox = Arc::clone(&self.inbox);
            self.services.runtime.spawn_blocking(move || {
                let r1 = img_cache.prune_expired(img_ttl_days).unwrap_or(0);
                let r2 = img_cache.prune_to_budget(budget_bytes).unwrap_or(0);
                if r1 + r2 > 0 {
                    img_loader.clear_memory_cache();
                }
                let _ = data_cache.prune_expired(data_ttl_days);
                let image = img_cache.total_size_bytes().unwrap_or((0, 0));
                let data = data_cache.total_size_bytes().unwrap_or((0, 0));
                let player_bytes = dir_total_bytes(&player_dir);
                if let Ok(mut q) = inbox.lock() {
                    q.push(AsyncEvent::CacheStatsUpdated {
                        image,
                        data,
                        player_bytes,
                    });
                }
            });
            if let Some(msg) = toast {
                self.show_toast(msg);
            }
        }
        cx.notify();
    }

    /// 持久化全局播放与图片缓存偏好，并按新预算即时修剪缓存目录
    #[allow(dead_code)]
    pub fn save_playback_prefs(&mut self, cx: &mut Context<Self>) {
        self.app_settings.video_backend = self.video_backend;
        self.app_settings.hdr_mode = self.hdr_mode;
        self.app_settings.anime4k_preset = self.anime4k_preset;
        self.app_settings.image_cache_budget_mb = self.image_cache_budget_mb;
        self.save_app_settings(Some("播放与缓存偏好已保存"), cx);
    }

    pub fn refresh_cache_stats(&mut self) {
        let img_cache = Arc::clone(&self.services.image_cache);
        let data_cache = Arc::clone(&self.services.data_cache);
        let dir = self.app_settings.effective_player_cache_dir();
        let inbox = Arc::clone(&self.inbox);
        self.services.runtime.spawn_blocking(move || {
            let image = img_cache.total_size_bytes().unwrap_or((0, 0));
            let data = data_cache.total_size_bytes().unwrap_or((0, 0));
            let player_bytes = dir_total_bytes(&dir);
            if let Ok(mut q) = inbox.lock() {
                q.push(AsyncEvent::CacheStatsUpdated {
                    image,
                    data,
                    player_bytes,
                });
            }
        });
    }

    pub fn clear_player_cache(&mut self, cx: &mut Context<Self>) {
        let dir = self.app_settings.effective_player_cache_dir();
        let mut removed = 0usize;
        if let Ok(entries) = std::fs::read_dir(&dir) {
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
        }
        self.refresh_cache_stats();
        self.show_toast(format!("已清理 {removed} 项播放器缓存"));
        cx.notify();
    }

    pub fn pick_player_cache_dir(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择播放磁盘缓存目录".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(dir) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| {
                    this.app_settings.player_cache_dir = dir.to_string_lossy().into_owned();
                    this.save_app_settings(Some("已更新磁盘缓存目录"), cx);
                    this.refresh_cache_stats();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn clear_data_cache(&mut self, cx: &mut Context<Self>) {
        match self.services.data_cache.clear_all() {
            Ok(_) => {
                self.data_cache_stats = (0, 0);
                self.home_feed_cache_key = None;
                self.refresh_cache_stats();
                self.show_toast("已清空数据缓存");
            }
            Err(e) => {
                self.show_toast(format!("清空数据缓存失败: {e}"));
            }
        }
        cx.notify();
    }

    pub fn clear_image_cache(&mut self, cx: &mut Context<Self>) {
        match self.services.image_cache.clear_all() {
            Ok(_) => {
                self.services.image_loader.clear_memory_cache();
                self.cache_stats = (0, 0);
                self.refresh_cache_stats();
                self.show_toast("已清空图片缓存");
            }
            Err(e) => {
                self.show_toast(format!("清理缓存失败: {e}"));
            }
        }
        cx.notify();
    }

    pub fn refresh_home(&mut self, cx: &mut Context<Self>) {
        self.start_home_fetch(matches!(self.route, AppRoute::Aggregate));
        cx.notify();
    }

    fn is_any_route_loading(&self) -> bool {
        self.home_loading
            || self.aggregate_loading
            || self.favorites_loading
            || self.library_loading
            || self.detail_loading
            || self.search_loading
            || self.srv_connecting
    }

    pub fn refresh_current_route(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let already_spinning = self.is_any_route_loading()
            || self.refresh_spin_until.is_some_and(|until| now < until);
        if !already_spinning {
            self.refresh_spin_started_at = now;
        }
        // 最短保留 650ms 的顺滑旋转反馈，即使请求秒回也清晰可见
        self.refresh_spin_until = Some(now + Duration::from_millis(650));

        match self.route.clone() {
            AppRoute::Home => self.refresh_home(cx),
            AppRoute::Aggregate => self.refresh_aggregate(cx),
            AppRoute::Favorites => self.refresh_favorites(cx),
            AppRoute::Library { .. } => self.reload_current_library(false, cx),
            AppRoute::Detail { item } => self.open_detail(item, cx),
            AppRoute::Search => self.run_search_now(cx),
            _ => cx.notify(),
        }
    }

    fn start_home_fetch(&mut self, aggregate_all: bool) {
        let providers = self.services.enabled_providers();
        if providers.is_empty() {
            self.home_feed = Arc::new(HomeFeed::default());
            self.home_feed_cache_key = None;
            self.home_loaded_server_id = None;
            self.home_requested_server_id = None;
            self.home_loading = false;
            return;
        }
        self.home_req_id = self.home_req_id.wrapping_add(1);
        let req_id = self.home_req_id;
        self.home_loading = true;
        let selected = if aggregate_all {
            None
        } else {
            self.selected_server_id.clone()
        };
        self.home_requested_server_id = selected.clone();
        let cache_key = format!(
            "home:v2:agg={aggregate_all}:srv={}",
            selected.as_deref().unwrap_or("all")
        );
        let use_cache = self.app_settings.data_cache_enabled;
        let ttl_days = self.app_settings.data_cache_ttl_days;
        let data_cache = Arc::clone(&self.services.data_cache);

        if self.home_feed_cache_key.as_deref() != Some(cache_key.as_str()) {
            let cached = if use_cache {
                data_cache
                    .get_json::<HomeFeed>(&cache_key, ttl_days)
                    .filter(|f| !f.banners.is_empty() || !f.latest_by_library.is_empty())
            } else {
                None
            };
            if let Some(feed) = cached {
                self.home_feed = Arc::new(feed);
                self.home_feed_is_aggregate = aggregate_all;
                self.home_feed_cache_key = Some(cache_key.clone());
                self.banner_index = 0;
                self.banner_last_switch = Instant::now();
            } else {
                self.home_feed = Arc::new(HomeFeed::default());
                self.home_feed_cache_key = Some(cache_key.clone());
                self.banner_index = 0;
            }
        }

        let inbox = Arc::clone(&self.inbox);
        self.services.runtime.spawn(async move {
            let feed = MediaAggregator::fetch_home(providers, selected.as_deref()).await;
            if use_cache && (!feed.banners.is_empty() || !feed.latest_by_library.is_empty()) {
                let _ = data_cache.put_json(&cache_key, &feed);
            }
            if let Ok(mut q) = inbox.lock() {
                q.push(AsyncEvent::HomeLoaded {
                    req_id,
                    aggregate_all,
                    server_id: selected,
                    feed,
                });
            }
        });
    }

    /// 拉取跨服聚合页分组数据（支持数据缓存瞬时回显 + 后台并发刷新）
    pub fn refresh_aggregate(&mut self, cx: &mut Context<Self>) {
        let providers = self.services.enabled_providers();
        if providers.is_empty() {
            self.aggregate_feed = Arc::new(AggregateFeed::default());
            self.aggregate_loading = false;
            cx.notify();
            return;
        }
        self.aggregate_req_id = self.aggregate_req_id.wrapping_add(1);
        let req_id = self.aggregate_req_id;
        self.aggregate_loading = true;
        let cache_key = "aggregate:v3:all".to_string();
        let use_cache = self.app_settings.data_cache_enabled;
        let ttl_days = self.app_settings.data_cache_ttl_days;
        let data_cache = Arc::clone(&self.services.data_cache);

        if use_cache
            && self.aggregate_feed.servers.is_empty()
            && let Some(cached) = data_cache.get_json::<AggregateFeed>(&cache_key, ttl_days)
            && !cached.servers.is_empty()
        {
            self.aggregate_feed = Arc::new(cached);
        }

        let inbox = Arc::clone(&self.inbox);
        self.services.runtime.spawn(async move {
            let feed = MediaAggregator::fetch_aggregate(providers).await;
            if use_cache && !feed.servers.is_empty() {
                let _ = data_cache.put_json(&cache_key, &feed);
            }
            if let Ok(mut q) = inbox.lock() {
                q.push(AsyncEvent::AggregateLoaded { req_id, feed });
            }
        });
        cx.notify();
    }

    /// 首页仅在首次或切换至未加载的新服务器时拉取；切回已加载的首页不主动刷新
    pub fn ensure_home_loaded(&mut self, cx: &mut Context<Self>) {
        if self.servers.is_empty() {
            return;
        }
        let target = self.selected_server_id.clone();
        let has_data =
            !self.home_feed.banners.is_empty() || !self.home_feed.latest_by_library.is_empty();
        let already_loaded = !self.home_feed_is_aggregate
            && self.home_loaded_server_id == target
            && (target.is_some() || has_data);
        let in_flight_same = self.home_loading && self.home_requested_server_id == target;
        if !already_loaded && !in_flight_same {
            self.start_home_fetch(false);
            cx.notify();
        }
    }

    /// 聚合页仅在首次加载前拉取；之后切换回聚合页不主动刷新
    pub fn ensure_aggregate_loaded(&mut self, cx: &mut Context<Self>) {
        if !self.aggregate_loaded_once && !self.aggregate_loading && !self.servers.is_empty() {
            self.refresh_aggregate(cx);
        }
    }

    /// 点击聚合页服务器标题后，切换并跳转至对应服务器首页
    pub fn jump_to_server_home(&mut self, server_id: String, cx: &mut Context<Self>) {
        self.selected_server_id = Some(server_id);
        self.aggregate_sort_open = false;
        self.dropdown_motion.clear("agg:sort");
        self.close_server_menus();
        self.navigate(AppRoute::Home, cx);
        self.ensure_home_loaded(cx);
    }

    /// 收藏页仅在首次或切换至未加载的新服务器时拉取；切回已加载的收藏页不主动刷新
    pub fn ensure_favorites_loaded(&mut self, cx: &mut Context<Self>) {
        if self.servers.is_empty() {
            return;
        }
        let target = self.selected_server_id.clone();
        let already_loaded =
            self.favorites_loaded_once && self.favorites_loaded_server_id == target;
        let in_flight_same =
            self.favorites_loading && self.favorites_requested_server_id == target;
        if !already_loaded && !in_flight_same {
            self.refresh_favorites(cx);
        }
    }

    pub fn refresh_favorites(&mut self, cx: &mut Context<Self>) {
        let providers = self.services.enabled_providers();
        if providers.is_empty() {
            Arc::make_mut(&mut self.favorite_items).clear();
            self.favorites_loading = false;
            self.favorites_loaded_server_id = None;
            self.favorites_requested_server_id = None;
            self.favorites_loaded_once = false;
            return;
        }
        self.item_last_watched = self
            .services
            .history_store
            .last_watched_by_item()
            .unwrap_or_default();
        self.smooth_scroll.cancel("page:favorites");
        self.scroll_handle_for("page:favorites")
            .set_offset(point(px(0.), px(0.)));
        self.favorites_base_scroll_handle()
            .set_offset(point(px(0.), px(0.)));
        self.favorites_req_id = self.favorites_req_id.wrapping_add(1);
        let req_id = self.favorites_req_id;
        self.favorites_loading = true;
        let selected = self.selected_server_id.clone();
        self.favorites_requested_server_id = selected.clone();
        let cache_key = format!(
            "favorites:v3:srv={}",
            selected.as_deref().unwrap_or("all")
        );
        let use_cache = self.app_settings.data_cache_enabled;
        let ttl_days = self.app_settings.data_cache_ttl_days;
        let data_cache = Arc::clone(&self.services.data_cache);

        if use_cache
            && let Some(cached_items) = data_cache.get_json::<Vec<MediaItem>>(&cache_key, ttl_days)
        {
            self.favorite_items = Arc::new(cached_items);
            self.favorite_warnings.clear();
        }

        let inbox = Arc::clone(&self.inbox);
        self.services.runtime.spawn(async move {
            let (items, warnings) =
                MediaAggregator::fetch_favorites(providers, selected.as_deref(), 200).await;
            if use_cache && (warnings.is_empty() || !items.is_empty()) {
                let _ = data_cache.put_json(&cache_key, &items);
            }
            if let Ok(mut q) = inbox.lock() {
                q.push(AsyncEvent::FavoritesLoaded {
                    req_id,
                    server_id: selected,
                    items,
                    warnings,
                });
            }
        });
        cx.notify();
    }

    pub fn open_library(
        &mut self,
        server_id: String,
        library_id: String,
        library_name: String,
        cx: &mut Context<Self>,
    ) {
        let is_genre = library_id.starts_with("genre:");
        let media_kind = match library_id.as_str() {
            "kind:movie" => Some(MediaKind::Movie),
            "kind:series" => Some(MediaKind::Series),
            _ => None,
        };
        self.library_query = ItemQuery {
            library_id: if is_genre || media_kind.is_some() {
                None
            } else {
                Some(library_id.clone())
            },
            media_kind,
            genre: library_id.strip_prefix("genre:").map(str::to_string),
            start_index: 0,
            limit: 60,
            ..Default::default()
        };
        Arc::make_mut(&mut self.library_items).clear();
        self.library_total = 0;
        self.library_loading = true;
        self.smooth_scroll.cancel("page:library");
        self.library_base_scroll_handle()
            .set_offset(point(px(0.), px(0.)));
        self.navigate(
            AppRoute::Library {
                server_id,
                library_id,
                library_name,
            },
            cx,
        );
        self.reload_current_library(false, cx);
    }

    pub fn reload_current_library(&mut self, append: bool, cx: &mut Context<Self>) {
        let AppRoute::Library { server_id, .. } = &self.route else {
            return;
        };
        let Some(provider) = self.services.get_provider(server_id) else {
            self.library_loading = false;
            return;
        };
        if !append {
            self.smooth_scroll.cancel("page:library");
            self.library_base_scroll_handle()
                .set_offset(point(px(0.), px(0.)));
        }
        self.library_query.start_index = if append {
            self.library_items.len()
        } else {
            0
        };
        self.library_req_id = self.library_req_id.wrapping_add(1);
        let req_id = self.library_req_id;
        self.library_loading = true;
        let query = self.library_query.clone();
        let cache_key = format!(
            "library:v2:{server_id}:{}",
            serde_json::to_string(&query).unwrap_or_default()
        );
        let use_cache = !append && self.app_settings.data_cache_enabled;
        let ttl_days = self.app_settings.data_cache_ttl_days;
        let data_cache = Arc::clone(&self.services.data_cache);

        if use_cache
            && self.library_items.is_empty()
            && let Some(cached) = data_cache.get_json::<CachedLibraryPage>(&cache_key, ttl_days)
        {
            self.library_items = Arc::new(cached.items);
            self.library_total = cached.total;
        }

        let inbox = Arc::clone(&self.inbox);
        self.services.runtime.spawn(async move {
            match provider.query_items(&query).await {
                Ok(paged) => {
                    if use_cache {
                        let _ = data_cache.put_json(
                            &cache_key,
                            &CachedLibraryPage {
                                items: paged.items.clone(),
                                total: paged.total_count,
                            },
                        );
                    }
                    if let Ok(mut q) = inbox.lock() {
                        q.push(AsyncEvent::LibraryLoaded {
                            req_id,
                            append,
                            items: paged.items,
                            total: paged.total_count,
                            error: None,
                        });
                    }
                }
                Err(e) => {
                    if let Ok(mut q) = inbox.lock() {
                        q.push(AsyncEvent::LibraryLoaded {
                            req_id,
                            append,
                            items: Vec::new(),
                            total: 0,
                            error: Some(e.to_string()),
                        });
                    }
                }
            }
        });
        cx.notify();
    }

    fn start_detail_fetch(&mut self, item: &MediaItem) {
        let Some(provider) = self.services.get_provider(&item.server_id) else {
            self.detail_loading = false;
            return;
        };
        // 预先触发剧照下载，与详情 API 并发就绪
        let preload_hero_url = if item.kind == MediaKind::Episode {
            match self.app_settings.episode_backdrop_style {
                EpisodeBackdropStyle::PreferEpisode => item
                    .episode_still_url()
                    .or(item.backdrop_url.as_deref())
                    .or(item.poster_url.as_deref()),
                EpisodeBackdropStyle::PreferSeries => item
                    .backdrop_url
                    .as_deref()
                    .or_else(|| item.episode_still_url())
                    .or(item.poster_url.as_deref()),
            }
        } else {
            item.backdrop_url.as_deref().or(item.poster_url.as_deref())
        };
        let _ = self
            .services
            .fetch_image(preload_hero_url, &item.server_id, true);
        self.detail_req_id = self.detail_req_id.wrapping_add(1);
        let req_id = self.detail_req_id;
        self.detail_loading = true;
        let iid = item.id.clone();
        let cache_key = format!("detail:v3:{}:{}", item.server_id, item.id);
        let use_cache = self.app_settings.data_cache_enabled;
        let ttl_days = self.app_settings.data_cache_ttl_days;
        let data_cache = Arc::clone(&self.services.data_cache);

        if use_cache
            && let Some(bundle) = data_cache.get_json::<CachedDetailBundle>(&cache_key, ttl_days)
        {
            self.detail_data = Some(bundle.detail);
            self.detail_series_tree = bundle.tree;
            self.init_default_selected_episode();
            self.apply_detail_preferred_selections();
        }

        let series_id_for_tree = match item.kind {
            MediaKind::Series => Some(item.id.clone()),
            MediaKind::Episode => item.series_id.clone(),
            _ => None,
        };
        let inbox = Arc::clone(&self.inbox);
        self.services.runtime.spawn(async move {
            let detail_fut = async { provider.get_item_detail(&iid).await.ok() };
            let tree_fut = async {
                if let Some(series_id) = series_id_for_tree {
                    provider.get_seasons_and_episodes(&series_id).await.ok()
                } else {
                    None
                }
            };
            let (detail, tree) = tokio::join!(detail_fut, tree_fut);
            if use_cache
                && let Some(ref d) = detail
            {
                let _ = data_cache.put_json(
                    &cache_key,
                    &CachedDetailBundle {
                        detail: d.clone(),
                        tree: tree.clone(),
                    },
                );
            }
            if let Ok(mut q) = inbox.lock() {
                q.push(AsyncEvent::DetailLoaded {
                    req_id,
                    detail,
                    tree,
                });
            }
        });
    }

    pub fn open_detail(&mut self, item: MediaItem, cx: &mut Context<Self>) {
        self.detail_data = None;
        self.detail_series_tree = None;
        self.selected_episode_id = None;
        self.selected_episode_detail = None;
        self.selected_episode_req_id = self.selected_episode_req_id.wrapping_add(1);
        self.selected_source_idx = 0;
        self.selected_season_num = None;
        self.selected_audio_stream_idx = None;
        self.selected_subtitle_stream_idx = None;
        self.selected_secondary_subtitle_stream_idx = None;
        self.open_detail_dropdown = None;
        self.detail_dropdown_closed_at = None;
        for key in [
            "page:detail",
            "row:detail-episodes",
            "row:detail-cast",
            "row:detail-chapters",
            "row:detail-gallery",
            "row:detail-media-info",
            "row:detail-related",
        ] {
            self.smooth_scroll.cancel(key);
            self.scroll_handle_for(key)
                .set_offset(point(px(0.), px(0.)));
        }
        let item_for_fetch = item.clone();
        self.start_detail_fetch(&item_for_fetch);
        self.navigate(AppRoute::Detail { item }, cx);
    }

    /// 统一启动真实服务器直链播放（同时建立剧集联播队列以支持上一集/下一集）
    pub fn launch_item_playback(
        &mut self,
        item: MediaItem,
        media_source_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.launch_item_playback_inner(item, media_source_id, None, cx);
    }

    /// 从指定章节/时间戳起播影片（保持剧集联播队列与当前选中片源）
    pub fn launch_item_playback_from(
        &mut self,
        item: MediaItem,
        media_source_id: Option<String>,
        start_sec: f64,
        cx: &mut Context<Self>,
    ) {
        self.launch_item_playback_inner(item, media_source_id, Some(start_sec.max(0.0)), cx);
    }

    fn launch_item_playback_inner(
        &mut self,
        item: MediaItem,
        media_source_id: Option<String>,
        resume_override: Option<f64>,
        cx: &mut Context<Self>,
    ) {
        // 优先从当前详情树构建全部单集队列
        let detail_flat: Vec<MediaItem> = self
            .detail_series_tree
            .as_ref()
            .map(|tree| {
                tree.episodes_by_season
                    .iter()
                    .flat_map(|(_, eps)| eps.iter().cloned())
                    .collect()
            })
            .unwrap_or_default();

        match item.kind {
            MediaKind::Series
                if !detail_flat.is_empty()
                    && detail_flat
                        .first()
                        .and_then(|e| e.series_id.as_deref())
                        == Some(item.id.as_str()) =>
            {
                let start_idx = detail_flat
                    .iter()
                    .position(|ep| !ep.played && ep.position_sec > 10.0)
                    .or_else(|| detail_flat.iter().position(|ep| !ep.played))
                    .unwrap_or(0);
                self.playback_queue = detail_flat;
                self.playback_queue_idx = start_idx;
            }
            MediaKind::Series => {
                // 直接从首页 Hero 或剧集列表点击剧集播放时：内置播放器立即开窗，与选集队列拉取并行执行
                let sid = item.server_id.clone();
                let series_id = item.id.clone();
                let title = item.title.clone();
                if let Some(provider) = self.services.get_provider(&sid) {
                    let external_mode = self.app_settings.external_player.as_str();
                    let use_external = (external_mode == "mpv"
                        && detect_mpv_exe(&self.app_settings.external_mpv_path).is_some())
                        || (external_mode == "potplayer"
                            && detect_potplayer_exe(&self.app_settings.external_potplayer_path)
                                .is_some());

                    let prelim_session_id = if !use_external {
                        let mut prelim = self.build_base_play_payload(
                            &item,
                            title.clone(),
                            None,
                            false,
                            false,
                            None,
                            Vec::new(),
                            0,
                        );
                        prelim.start_position_sec = resume_override.unwrap_or(0.0);
                        Some(self.services.supervisor.launch(prelim))
                    } else {
                        None
                    };

                    let supervisor = self.services.supervisor.clone();
                    let inbox = Arc::clone(&self.inbox);
                    self.services.runtime.spawn(async move {
                        match provider.get_seasons_and_episodes(&series_id).await {
                            Ok(tree) => {
                                let flat: Vec<MediaItem> = tree
                                    .episodes_by_season
                                    .into_iter()
                                    .flat_map(|(_, eps)| eps)
                                    .collect();
                                if flat.is_empty() {
                                    if let Some(ref psid) = prelim_session_id {
                                        supervisor.abort_session(Some(psid));
                                    }
                                    if let Ok(mut q) = inbox.lock() {
                                        q.push(AsyncEvent::Toast(format!(
                                            "「{title}」暂无可播放分集"
                                        )));
                                    }
                                } else if let Ok(mut q) = inbox.lock() {
                                    q.push(AsyncEvent::SeriesPlayQueueReady {
                                        episodes: flat,
                                        media_source_id,
                                        in_place: prelim_session_id.is_some(),
                                        session_id: prelim_session_id,
                                    });
                                }
                            }
                            Err(e) => {
                                if let Some(ref psid) = prelim_session_id {
                                    supervisor.abort_session(Some(psid));
                                }
                                if let Ok(mut q) = inbox.lock() {
                                    q.push(AsyncEvent::Toast(format!("加载剧集选集失败: {e}")));
                                }
                            }
                        }
                    });
                    cx.notify();
                    return;
                }
                self.playback_queue = vec![item];
                self.playback_queue_idx = 0;
            }
            MediaKind::Episode if detail_flat.iter().any(|ep| ep.id == item.id) => {
                let idx = detail_flat
                    .iter()
                    .position(|ep| ep.id == item.id)
                    .unwrap_or(0);
                self.playback_queue = detail_flat;
                self.playback_queue_idx = idx;
            }
            MediaKind::Episode => {
                // 从首页「继续观看」等入口直接点播单集时，先立即起播，再异步补齐同剧集队列
                let cur_id = item.id.clone();
                let sid = item.server_id.clone();
                let series_id = item.series_id.clone();
                self.playback_queue = vec![item];
                self.playback_queue_idx = 0;
                if let (Some(series_id), Some(provider)) =
                    (series_id, self.services.get_provider(&sid))
                {
                    let inbox = Arc::clone(&self.inbox);
                    self.services.runtime.spawn(async move {
                        if let Ok(tree) = provider.get_seasons_and_episodes(&series_id).await {
                            let flat: Vec<MediaItem> = tree
                                .episodes_by_season
                                .into_iter()
                                .flat_map(|(_, eps)| eps)
                                .collect();
                            if !flat.is_empty()
                                && let Ok(mut q) = inbox.lock()
                            {
                                q.push(AsyncEvent::PlaybackQueueResolved {
                                    items: flat,
                                    current_item_id: cur_id,
                                });
                            }
                        }
                    });
                }
            }
            _ => {
                self.playback_queue = vec![item];
                self.playback_queue_idx = 0;
            }
        }

        self.dispatch_queue_item(media_source_id, false, resume_override, cx);
    }

    /// 响应播放器发来的上一集 (`-1`) / 下一集 (`+1`) 请求
    pub fn switch_episode_in_player(&mut self, delta: i32, cx: &mut Context<Self>) {
        if self.playback_queue.is_empty() {
            return;
        }
        let target = self.playback_queue_idx as isize + delta as isize;
        if target < 0 || target >= self.playback_queue.len() as isize {
            self.show_toast(if delta < 0 {
                "已经是第一集了"
            } else {
                "已经是最后一集了"
            });
            cx.notify();
            return;
        }
        self.playback_queue_idx = target as usize;
        self.dispatch_queue_item(None, true, None, cx);
    }

    /// 响应播放器选集抽屉直接跳转指定集数索引
    pub fn switch_episode_to_index(&mut self, idx: usize, cx: &mut Context<Self>) {
        if self.playback_queue.is_empty() {
            return;
        }
        if idx >= self.playback_queue.len() {
            self.show_toast("目标集数超出当前播放列表");
            cx.notify();
            return;
        }
        if idx == self.playback_queue_idx {
            return;
        }
        self.playback_queue_idx = idx;
        self.dispatch_queue_item(None, true, None, cx);
    }

    /// 响应播放器画质抽屉的无缝线路热切请求（保留当前播放进度）
    pub fn switch_route_in_player(
        &mut self,
        route_id: String,
        resume_position_sec: f64,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.playback_queue.get(self.playback_queue_idx).cloned() else {
            return;
        };
        if let Err(e) = self
            .services
            .server_store
            .set_active_route(&item.server_id, &route_id)
        {
            self.show_toast(format!("切换线路失败: {e}"));
            cx.notify();
            return;
        }
        self.servers = self.services.reload_providers();
        self.show_toast("正在原进度热切线路...");
        self.dispatch_queue_item(self.active_media_source_id.clone(), true, Some(resume_position_sec), cx);
    }

    pub fn resolve_options_for_server(
        &self,
        server_id: &str,
        quality: PlaybackQuality,
    ) -> PlaybackResolveOptions {
        PlaybackResolveOptions {
            strm_direct_play: self.app_settings.extra_for_server(server_id).strm_direct_play,
            strip_cross_origin_token: self.app_settings.strm_strip_cross_origin_token,
            quality,
        }
    }

    pub fn switch_quality_in_player(
        &mut self,
        quality: PlaybackQuality,
        resume_position_sec: f64,
        cx: &mut Context<Self>,
    ) {
        self.active_playback_quality = quality;
        if let Ok(mut g) = self.preloaded_next.lock() {
            *g = None;
        }
        self.show_toast(format!("正在切换画质为 {}...", quality.display_name()));
        self.dispatch_queue_item(
            self.active_media_source_id.clone(),
            true,
            Some(resume_position_sec),
            cx,
        );
    }

    fn format_queue_title(item: &MediaItem) -> String {
        if let Some(series) = item.series_name.as_deref()
            && !series.trim().is_empty()
            && !item.title.contains(series)
        {
            format!("{series} · {}", item.title)
        } else {
            item.title.clone()
        }
    }

    /// 获取当前用于片源/音轨/字幕/章节/媒体信息展示的详情数据（优先选中单集，否则回退主详情）
    pub fn active_media_detail(&self) -> Option<&MediaDetail> {
        self.selected_episode_detail
            .as_ref()
            .or(self.detail_data.as_ref())
    }

    /// 剧集树就绪后初始化默认选中集（单集页选本集，剧集页优先断点集 → 未看集 → 第 1 集）
    fn init_default_selected_episode(&mut self) {
        let Some(tree) = self.detail_series_tree.clone() else {
            return;
        };
        if tree.seasons.is_empty() {
            return;
        }
        let already_valid = self.selected_episode_id.as_deref().is_some_and(|id| {
            tree.episodes_by_season
                .iter()
                .any(|(_, eps)| eps.iter().any(|e| e.id == id))
        });
        if already_valid {
            return;
        }

        let current_item = self.detail_data.as_ref().map(|d| &d.item).or_else(|| {
            if let AppRoute::Detail { item } = &self.route {
                Some(item)
            } else {
                None
            }
        });
        let target_ep = if let Some(cur) = current_item
            && cur.kind == MediaKind::Episode
        {
            tree.episodes_by_season
                .iter()
                .flat_map(|(_, eps)| eps.iter())
                .find(|ep| ep.id == cur.id)
                .cloned()
        } else {
            let flat = tree
                .episodes_by_season
                .iter()
                .flat_map(|(_, eps)| eps.iter());
            let mut first_unplayed: Option<MediaItem> = None;
            let mut first_any: Option<MediaItem> = None;
            let mut resumed: Option<MediaItem> = None;
            for ep in flat {
                if first_any.is_none() {
                    first_any = Some(ep.clone());
                }
                if !ep.played && first_unplayed.is_none() {
                    first_unplayed = Some(ep.clone());
                }
                if !ep.played && ep.position_sec > 10.0 && resumed.is_none() {
                    resumed = Some(ep.clone());
                    break;
                }
            }
            resumed.or(first_unplayed).or(first_any)
        };

        if let Some(ep) = target_ep {
            self.selected_episode_id = Some(ep.id.clone());
            if let Some(snum) = ep.season_number {
                self.selected_season_num = Some(snum);
            }
            self.fetch_selected_episode_detail(&ep);
        }
    }

    /// 选中详情页的某一集（高亮边框并静默拉取该集独立片源/音轨/字幕/章节信息）
    pub fn select_detail_episode(&mut self, ep: MediaItem, cx: &mut Context<Self>) {
        let already_same = self.selected_episode_id.as_deref() == Some(ep.id.as_str());
        self.selected_episode_id = Some(ep.id.clone());
        if let Some(snum) = ep.season_number {
            self.selected_season_num = Some(snum);
        }
        self.open_detail_dropdown = None;
        self.detail_dropdown_closed_at = None;
        if already_same && self.selected_episode_detail.as_ref().is_some_and(|d| d.item.id == ep.id) {
            cx.notify();
            return;
        }
        self.fetch_selected_episode_detail(&ep);
        cx.notify();
    }

    /// 静默拉取指定单集的 `MediaDetail`（复用主详情 / 数据缓存瞬时回显，不触发全页加载圈）
    fn fetch_selected_episode_detail(&mut self, ep: &MediaItem) {
        if let Some(d) = &self.detail_data
            && d.item.id == ep.id
        {
            self.selected_episode_req_id = self.selected_episode_req_id.wrapping_add(1);
            self.selected_episode_detail = Some(d.clone());
            self.apply_detail_preferred_selections();
            return;
        }
        let Some(provider) = self.services.get_provider(&ep.server_id) else {
            return;
        };
        self.selected_episode_req_id = self.selected_episode_req_id.wrapping_add(1);
        let req_id = self.selected_episode_req_id;
        let cache_key = format!("detail_ep:v1:{}:{}", ep.server_id, ep.id);
        let use_cache = self.app_settings.data_cache_enabled;
        let ttl_days = self.app_settings.data_cache_ttl_days;
        let data_cache = Arc::clone(&self.services.data_cache);

        if use_cache
            && let Some(cached) = data_cache.get_json::<MediaDetail>(&cache_key, ttl_days)
        {
            self.selected_episode_detail = Some(cached);
            self.apply_detail_preferred_selections();
        } else {
            self.selected_episode_detail = None;
        }

        let ep_id = ep.id.clone();
        let inbox = Arc::clone(&self.inbox);
        self.services.runtime.spawn(async move {
            let detail = provider.get_item_detail(&ep_id).await.ok();
            if use_cache
                && let Some(ref d) = detail
            {
                let _ = data_cache.put_json(&cache_key, d);
            }
            if let Ok(mut q) = inbox.lock() {
                q.push(AsyncEvent::EpisodeDetailLoaded { req_id, detail });
            }
        });
    }

    /// 根据详情页当前选中的版本与首选语言偏好，自动匹配音轨/主字幕/次字幕
    pub fn apply_stream_language_prefs(&mut self) {
        self.selected_audio_stream_idx = None;
        self.selected_subtitle_stream_idx = None;
        self.selected_secondary_subtitle_stream_idx = None;
        let Some(det) = self
            .selected_episode_detail
            .as_ref()
            .or(self.detail_data.as_ref())
        else {
            return;
        };
        let Some(src) = det
            .media_sources
            .get(self.selected_source_idx)
            .or_else(|| det.media_sources.first())
        else {
            return;
        };

        let audio_pref = self.app_settings.preferred_audio_lang.trim();
        if !audio_pref.is_empty() && audio_pref != "default" {
            if let Some(st) = src.streams.iter().find(|s| {
                s.kind.eq_ignore_ascii_case("Audio")
                    && match_language_code(
                        s.language.as_deref(),
                        Some(s.display_title.as_str()),
                        audio_pref,
                    )
            }) {
                self.selected_audio_stream_idx = Some(st.index);
            }
        }

        let sub_pref = self.app_settings.preferred_subtitle_lang.trim();
        if sub_pref == "off" {
            self.selected_subtitle_stream_idx = Some(-1);
        } else if !sub_pref.is_empty() && sub_pref != "default" {
            if let Some(st) = src.streams.iter().find(|s| {
                s.kind.eq_ignore_ascii_case("Subtitle")
                    && match_language_code(
                        s.language.as_deref(),
                        Some(s.display_title.as_str()),
                        sub_pref,
                    )
            }) {
                self.selected_subtitle_stream_idx = Some(st.index);
            }
        }

        if self.app_settings.dual_subtitle {
            let sub2_pref = self.app_settings.preferred_secondary_subtitle_lang.trim();
            if !sub2_pref.is_empty() && sub2_pref != "off" && sub2_pref != "default" {
                let primary_idx = self.selected_subtitle_stream_idx;
                if let Some(st) = src.streams.iter().find(|s| {
                    s.kind.eq_ignore_ascii_case("Subtitle")
                        && Some(s.index) != primary_idx
                        && match_language_code(
                            s.language.as_deref(),
                            Some(s.display_title.as_str()),
                            sub2_pref,
                        )
                }) {
                    self.selected_secondary_subtitle_stream_idx = Some(st.index);
                }
            }
        }
    }

    /// 详情加载完成后按「首选版本」规则与首选语言自动选中默认片源及音字轨
    pub fn apply_detail_preferred_selections(&mut self) {
        if let Some(det) = self.active_media_detail() {
            if let Some(matched_idx) = match_preferred_version(
                &det.media_sources,
                &self.app_settings.preferred_version_rules,
            ) {
                self.selected_source_idx = matched_idx;
            } else if self.selected_source_idx >= det.media_sources.len() {
                self.selected_source_idx = 0;
            }
        } else {
            self.selected_source_idx = 0;
        }
        self.apply_stream_language_prefs();
    }

    /// 跳转浏览指定演职人员参演的全部作品
    pub fn open_person_works(
        &mut self,
        server_id: String,
        person_id: Option<String>,
        person_name: String,
        cx: &mut Context<Self>,
    ) {
        let lib_id = format!("person:{person_name}");
        self.library_query = ItemQuery {
            person_id: person_id.filter(|s| !s.trim().is_empty()),
            search_term: Some(person_name.clone()),
            start_index: 0,
            limit: 60,
            ..Default::default()
        };
        if self.library_query.person_id.is_some() {
            self.library_query.search_term = None;
        }
        Arc::make_mut(&mut self.library_items).clear();
        self.library_total = 0;
        self.library_loading = true;
        self.smooth_scroll.cancel("page:library");
        self.library_base_scroll_handle()
            .set_offset(point(px(0.), px(0.)));
        self.navigate(
            AppRoute::Library {
                server_id,
                library_id: lib_id,
                library_name: format!("演职人员：{person_name}"),
            },
            cx,
        );
        self.reload_current_library(false, cx);
    }

    /// 打开自定义 `mpv.conf`（不存在时先写入中文注释模板）
    pub fn open_mpv_conf_in_editor(&mut self, cx: &mut Context<Self>) {
        let path = mpv_conf_path();
        if !path.exists() {
            let tpl = "# Beaver 自定义 mpv.conf\n# 每行一项参数，保存后新起播播放器自动加载\n# 示例：\n# deband=yes\n# deband-iterations=2\n# profile=high-quality\n";
            let _ = std::fs::write(&path, tpl);
        }
        if !open_path_in_shell(&path) {
            self.show_toast(format!("打开失败，路径：{}", path.display()));
            cx.notify();
        }
    }

    /// 打开自定义 `input.conf`（不存在时先写入中文注释模板）
    pub fn open_input_conf_in_editor(&mut self, cx: &mut Context<Self>) {
        let path = mpv_input_conf_path();
        if !path.exists() {
            let tpl = "# Beaver 自定义 input.conf 快捷键\n# 格式：<按键> <mpv 命令>\n# 示例：\n# z add sub-delay -0.1\n# x add sub-delay +0.1\n# ctrl+r set video-rotate 90\n";
            let _ = std::fs::write(&path, tpl);
        }
        if !open_path_in_shell(&path) {
            self.show_toast(format!("打开失败，路径：{}", path.display()));
            cx.notify();
        }
    }

    /// 打开播放器日志目录
    pub fn open_mpv_logs_folder(&mut self, cx: &mut Context<Self>) {
        let dir = mpv_logs_dir();
        if !open_path_in_shell(&dir) {
            self.show_toast(format!("打开失败，路径：{}", dir.display()));
            cx.notify();
        }
    }

    /// 异步下载并按雪碧图网格裁剪单帧 Trickplay 缩略图，回传给播放器预览浮窗
    pub fn handle_trickplay_thumb_request(&self, thumb_index: u32) {
        let payload_opt = self
            .services
            .supervisor
            .state
            .lock()
            .ok()
            .and_then(|st| st.last_payload.clone());
        let Some(payload) = payload_opt else {
            return;
        };
        let Some(tp) = payload.trickplay.clone() else {
            return;
        };
        if tp.tile_width == 0 || tp.tile_height == 0 || tp.width == 0 || tp.height == 0 {
            return;
        }
        let per_sheet = tp.tile_width.saturating_mul(tp.tile_height);
        if per_sheet == 0 {
            return;
        }
        let sheet_idx = thumb_index / per_sheet;
        let in_sheet = thumb_index % per_sheet;
        let col = in_sheet % tp.tile_width;
        let row = in_sheet / tp.tile_width;

        let out_dir = beaver_core::image_cache_dir().join("trickplay");
        let _ = std::fs::create_dir_all(&out_dir);
        let safe_id: String = payload
            .item_id
            .as_deref()
            .unwrap_or(&payload.session_id)
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        let out_path = out_dir.join(format!("{safe_id}_{}_{}.jpg", tp.width, thumb_index));
        let supervisor = self.services.supervisor.clone();
        if out_path.is_file() {
            supervisor.send_app_message(AppToPlayer::TrickplayThumbReady {
                thumb_index,
                path: out_path.to_string_lossy().into_owned(),
            });
            return;
        }

        let sheet_url = tp.tile_url_template.replace("{index}", &sheet_idx.to_string());
        let server_proxy = payload
            .server_id
            .as_deref()
            .and_then(|sid| self.servers.iter().find(|s| s.id == sid))
            .map(|s| (s.proxy_mode, s.custom_proxy_url.clone()));
        let http_pool = self.services.http_pool.clone();
        let sheet_cache = Arc::clone(&self.trickplay_sheet_cache);
        let headers = payload.http_headers.clone();

        self.services.runtime.spawn(async move {
            let cached_img = sheet_cache.lock().ok().and_then(|c| {
                c.iter()
                    .find(|(u, idx, _)| u == &sheet_url && *idx == sheet_idx)
                    .map(|(_, _, img)| Arc::clone(img))
            });
            let sheet_img = match cached_img {
                Some(img) => img,
                None => {
                    let (pm, cp) = server_proxy.unwrap_or((ProxyMode::System, None));
                    let Ok(client) = http_pool.get_or_build(pm, cp.as_deref(), true) else {
                        return;
                    };
                    let mut req = client.get(&sheet_url).timeout(Duration::from_secs(10));
                    for (k, v) in &headers {
                        req = req.header(k, v);
                    }
                    let Ok(resp) = req.send().await else {
                        return;
                    };
                    if !resp.status().is_success() {
                        return;
                    }
                    let Ok(bytes) = resp.bytes().await else {
                        return;
                    };
                    let Ok(decoded) = image::load_from_memory(&bytes) else {
                        return;
                    };
                    let arc_img = Arc::new(decoded);
                    if let Ok(mut c) = sheet_cache.lock() {
                        if c.len() >= 4 {
                            c.pop_front();
                        }
                        c.push_back((sheet_url, sheet_idx, Arc::clone(&arc_img)));
                    }
                    arc_img
                }
            };

            let x = col * tp.width;
            let y = row * tp.height;
            if x + tp.width > sheet_img.width() || y + tp.height > sheet_img.height() {
                return;
            }
            let cropped = sheet_img.crop_imm(x, y, tp.width, tp.height);
            if cropped
                .save_with_format(&out_path, image::ImageFormat::Jpeg)
                .is_ok()
            {
                supervisor.send_app_message(AppToPlayer::TrickplayThumbReady {
                    thumb_index,
                    path: out_path.to_string_lossy().into_owned(),
                });
            }
        });
    }

    /// 根据详情页当前选中的版本、音轨、主字幕与次字幕流，解析传给播放器的预选轨道参数。
    fn resolve_detail_track_prefs(
        &self,
        item_id: &str,
        media_source_id: Option<&str>,
    ) -> (Option<i64>, Option<i64>, Option<String>, Option<i64>, Option<String>) {
        let Some(det) = self
            .selected_episode_detail
            .as_ref()
            .filter(|d| d.item.id == item_id)
            .or_else(|| self.detail_data.as_ref().filter(|d| d.item.id == item_id))
        else {
            return (None, None, None, None, None);
        };
        let src = if let Some(ms_id) = media_source_id {
            det.media_sources
                .iter()
                .find(|s| s.id == ms_id)
                .or_else(|| det.media_sources.get(self.selected_source_idx))
                .or_else(|| det.media_sources.first())
        } else {
            det.media_sources
                .get(self.selected_source_idx)
                .or_else(|| det.media_sources.first())
        };
        let Some(src) = src else {
            return (None, None, None, None, None);
        };

        let preferred_audio_track = self.selected_audio_stream_idx.and_then(|target_idx| {
            src.streams
                .iter()
                .filter(|s| s.kind.eq_ignore_ascii_case("Audio"))
                .position(|s| s.index == target_idx)
                .map(|pos| (pos + 1) as i64)
        });

        let resolve_sub = |sel: Option<i32>| -> (Option<i64>, Option<String>) {
            match sel {
                Some(-1) => (Some(0), None),
                Some(target_idx) => {
                    if let Some(st) = src
                        .streams
                        .iter()
                        .find(|s| s.kind.eq_ignore_ascii_case("Subtitle") && s.index == target_idx)
                    {
                        if st.is_external {
                            let match_title = if !st.display_title.trim().is_empty() {
                                st.display_title.trim().to_string()
                            } else if let Some(t) = st.title.as_deref().filter(|t| !t.trim().is_empty()) {
                                t.trim().to_string()
                            } else {
                                st.language.clone().unwrap_or_default()
                            };
                            if match_title.is_empty() {
                                (None, None)
                            } else {
                                (None, Some(match_title))
                            }
                        } else {
                            let emb_pos = src
                                .streams
                                .iter()
                                .filter(|s| s.kind.eq_ignore_ascii_case("Subtitle") && !s.is_external)
                                .position(|s| s.index == target_idx);
                            (emb_pos.map(|p| (p + 1) as i64), None)
                        }
                    } else {
                        (None, None)
                    }
                }
                None => (None, None),
            }
        };

        let (preferred_subtitle_track, preferred_subtitle_title) =
            resolve_sub(self.selected_subtitle_stream_idx);
        let (preferred_secondary_subtitle_track, preferred_secondary_subtitle_title) =
            if self.app_settings.dual_subtitle {
                resolve_sub(self.selected_secondary_subtitle_stream_idx)
            } else {
                (None, None)
            };

        (
            preferred_audio_track,
            preferred_subtitle_track,
            preferred_subtitle_title,
            preferred_secondary_subtitle_track,
            preferred_secondary_subtitle_title,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build_base_play_payload(
        &self,
        item: &MediaItem,
        title: String,
        media_source_id: Option<&str>,
        has_prev: bool,
        has_next: bool,
        episode_hint: Option<String>,
        episodes: Vec<PlayEpisodeSummary>,
        current_episode_index: usize,
    ) -> PlaySessionPayload {
        let routes: Vec<PlayRouteOption> = self
            .servers
            .iter()
            .find(|s| s.id == item.server_id)
            .map(|s| {
                s.routes
                    .iter()
                    .map(|r| PlayRouteOption {
                        route_id: r.id.clone(),
                        label: r.label.clone(),
                        latency_ms: r.last_latency_ms,
                        is_active: r.is_active,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let disk_cache_gb = self.app_settings.player_disk_cache_gb;
        let disk_cache_mb = disk_cache_gb.saturating_mul(1024);
        let disk_cache_dir = Some(
            self.app_settings
                .effective_player_cache_dir()
                .to_string_lossy()
                .into_owned(),
        );
        let custom_danmu_api_url = {
            let u = self.app_settings.custom_danmu_api_url.trim();
            if u.is_empty() {
                None
            } else {
                Some(u.to_string())
            }
        };
        let http_proxy = self
            .servers
            .iter()
            .find(|s| s.id == item.server_id)
            .and_then(|s| match s.proxy_mode {
                ProxyMode::Direct => None,
                ProxyMode::System => beaver_win32::detect_windows_system_proxy(),
                ProxyMode::Custom => s
                    .custom_proxy_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|u| !u.is_empty())
                    .map(|u| {
                        if u.contains("://") {
                            u.to_string()
                        } else {
                            format!("http://{u}")
                        }
                    }),
            });
        let preload_next_episode = self.app_settings.preload_next_episode
            && !self
                .app_settings
                .extra_for_server(&item.server_id)
                .disable_preload;
        let (pref_audio_track, pref_sub_track, pref_sub_title, pref_sub2_track, pref_sub2_title) =
            self.resolve_detail_track_prefs(&item.id, media_source_id);
        let d3d11_adapter = {
            let s = self.app_settings.d3d11_adapter.trim();
            if s.is_empty() {
                None
            } else {
                Some(s.to_string())
            }
        };
        let pref_audio_lang = {
            let s = self.app_settings.preferred_audio_lang.trim();
            if s.is_empty() || s == "default" {
                None
            } else {
                Some(s.to_string())
            }
        };
        let pref_sub_lang = {
            let s = self.app_settings.preferred_subtitle_lang.trim();
            if s.is_empty() || s == "default" {
                None
            } else {
                Some(s.to_string())
            }
        };
        let pref_sub2_lang = if self.app_settings.dual_subtitle {
            let s = self.app_settings.preferred_secondary_subtitle_lang.trim();
            if s.is_empty() || s == "off" || s == "default" {
                None
            } else {
                Some(s.to_string())
            }
        } else {
            None
        };
        let initial_scale_mode = if self.app_settings.remember_scale_mode {
            Some(self.app_settings.last_scale_mode.clone())
        } else {
            None
        };
        let mpv_conf = {
            let p = mpv_conf_path();
            p.is_file().then(|| p.to_string_lossy().into_owned())
        };
        let mpv_input_conf = {
            let p = mpv_input_conf_path();
            p.is_file().then(|| p.to_string_lossy().into_owned())
        };
        let mpv_log = if self.app_settings.enable_mpv_log {
            let file = mpv_logs_dir().join(format!(
                "mpv_{}.log",
                chrono::Local::now().format("%Y%m%d_%H%M%S")
            ));
            Some(file.to_string_lossy().into_owned())
        } else {
            None
        };
        let detail_chapters = self
            .detail_data
            .as_ref()
            .filter(|d| d.item.id == item.id)
            .map(|d| d.chapters.clone())
            .unwrap_or_default();

        let mut payload = PlaySessionPayload::new(title, String::new());
        payload.hdr_mode = self.hdr_mode;
        payload.video_backend = self.video_backend;
        payload.anime4k_preset = self.anime4k_preset;
        payload.server_id = Some(item.server_id.clone());
        payload.item_id = Some(item.id.clone());
        payload.media_source_id = media_source_id.map(str::to_string);
        payload.has_prev_episode = has_prev;
        payload.has_next_episode = has_next;
        payload.episode_hint = episode_hint;
        payload.episodes = episodes;
        payload.current_episode_index = current_episode_index;
        payload.routes = routes;
        payload.osd_auto_hide_sec = self.app_settings.osd_auto_hide_sec;
        payload.click_canvas_pause = self.app_settings.click_canvas_pause;
        payload.prevent_sleep = self.app_settings.prevent_sleep;
        payload.hwdec_mode = self.app_settings.hwdec_mode.clone();
        let active_sub = self.app_settings.active_subtitle_preset().normalized();
        payload.protect_ass_effects = active_sub.ass_override == SubAssOverride::No;
        payload.subtitle_scale = active_sub.scale_factor();
        payload.subtitle_active_preset = self.app_settings.subtitle_active_preset.min(1);
        payload.subtitle_presets = [
            self.app_settings.subtitle_presets[0].normalized(),
            self.app_settings.subtitle_presets[1].normalized(),
        ];
        payload.disk_cache_mb = disk_cache_mb;
        payload.cache_max_mb = self.app_settings.player_cache_max_mb;
        payload.cache_max_secs = self.app_settings.player_cache_max_secs;
        payload.disk_cache_gb = disk_cache_gb;
        payload.disk_cache_dir = disk_cache_dir;
        payload.danmaku_enabled = self.app_settings.danmaku_enabled_default;
        payload.danmaku_area = self.app_settings.danmaku_area.clone();
        payload.danmaku_opacity_pct = self.app_settings.danmaku_opacity_pct;
        payload.danmaku_block_top = self.app_settings.danmaku_block_top;
        payload.danmaku_block_bottom = self.app_settings.danmaku_block_bottom;
        payload.danmaku_block_color = self.app_settings.danmaku_block_color;
        payload.danmaku_block_keywords = self.app_settings.danmaku_block_tokens();
        payload.custom_danmu_api_url = custom_danmu_api_url;
        payload.preload_next_episode = preload_next_episode;
        payload.http_proxy = http_proxy;
        payload.preferred_audio_track = pref_audio_track;
        payload.preferred_subtitle_track = pref_sub_track;
        payload.preferred_subtitle_title = pref_sub_title;
        payload.preferred_secondary_subtitle_track = pref_sub2_track;
        payload.preferred_secondary_subtitle_title = pref_sub2_title;
        payload.preferred_audio_lang = pref_audio_lang;
        payload.preferred_subtitle_lang = pref_sub_lang;
        payload.preferred_secondary_subtitle_lang = pref_sub2_lang;
        payload.vo_driver = self.app_settings.vo_driver;
        payload.d3d11_adapter = d3d11_adapter;
        payload.start_fullscreen = self.app_settings.start_fullscreen;
        payload.default_speed = parse_default_speed(&self.app_settings.default_speed);
        payload.show_trickplay = self.app_settings.show_trickplay_thumbnails;
        payload.show_chapters = self.app_settings.show_chapter_markers;
        payload.initial_scale_mode = initial_scale_mode;
        payload.low_quality_decode = self.app_settings.low_quality_decode;
        payload.force_stereo_audio = self.app_settings.force_stereo_audio;
        payload.stretch_image_subs = self.app_settings.stretch_image_subs;
        payload.mpv_conf_path = mpv_conf;
        payload.mpv_input_conf_path = mpv_input_conf;
        payload.mpv_log_path = mpv_log;
        payload.chapters = detail_chapters;
        payload
    }

    fn dispatch_queue_item(
        &mut self,
        media_source_id: Option<String>,
        in_place: bool,
        resume_override: Option<f64>,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.playback_queue.get(self.playback_queue_idx).cloned() else {
            return;
        };
        if !in_place {
            self.active_playback_quality = self.app_settings.default_playback_quality;
        }
        self.active_media_source_id = media_source_id.clone();
        let resolve_opts =
            self.resolve_options_for_server(&item.server_id, self.active_playback_quality);
        let requested_quality = resolve_opts.quality;
        let total = self.playback_queue.len();
        let has_prev = self.playback_queue_idx > 0;
        let has_next = self.playback_queue_idx + 1 < total;
        let episode_hint = if total > 1 {
            Some(format!("第 {} / {total} 集", self.playback_queue_idx + 1))
        } else {
            None
        };
        let title = Self::format_queue_title(&item);

        // 组装选集抽屉摘要
        let episodes: Vec<PlayEpisodeSummary> = self
            .playback_queue
            .iter()
            .enumerate()
            .map(|(idx, ep)| PlayEpisodeSummary {
                item_id: ep.id.clone(),
                title: ep.title.clone(),
                episode_code: match (ep.season_number, ep.episode_number) {
                    (Some(s), Some(e)) => Some(format!("S{s}E{e}")),
                    (None, Some(e)) => Some(format!("E{e}")),
                    _ => Some(format!("第{}集", idx + 1)),
                },
                duration_sec: ep.duration_sec,
                played: ep.played,
            })
            .collect();
        let current_episode_index = self.playback_queue_idx;

        let Some(provider) = self.services.get_provider(&item.server_id) else {
            self.show_toast("未找到对应服务器的连接实例");
            cx.notify();
            return;
        };

        let mut base_payload = self.build_base_play_payload(
            &item,
            title.clone(),
            media_source_id.as_deref(),
            has_prev,
            has_next,
            episode_hint,
            episodes,
            current_episode_index,
        );
        base_payload.start_position_sec = resume_override.unwrap_or(item.position_sec.max(0.0));

        let external_mode = self.app_settings.external_player.clone();
        let ext_mpv_custom = self.app_settings.external_mpv_path.clone();
        let ext_pot_custom = self.app_settings.external_potplayer_path.clone();
        let use_external_mpv = !in_place
            && external_mode == "mpv"
            && detect_mpv_exe(&ext_mpv_custom).is_some();
        let use_external_pot = !in_place
            && external_mode == "potplayer"
            && detect_potplayer_exe(&ext_pot_custom).is_some();
        let use_builtin = !use_external_mpv && !use_external_pot;

        // 内置播放器立即打开窗口（或同窗切集进入加载环），与后台直链解析并行执行
        let session_id = if use_builtin {
            if in_place {
                let sid = self.services.supervisor.current_session_id();
                self.services
                    .supervisor
                    .send_playload_for_session(sid.as_deref(), base_payload.clone());
                sid
            } else {
                Some(self.services.supervisor.launch(base_payload.clone()))
            }
        } else {
            None
        };

        let supervisor = self.services.supervisor.clone();
        let inbox = Arc::clone(&self.inbox);
        let history = self.services.history_store.clone();
        let preloaded_slot = Arc::clone(&self.preloaded_next);
        let http_pool_for_intro = self.services.http_pool.clone();
        let server_skip_mode = self.app_settings.server_skip_mode;
        let introdb_skip_mode = self.app_settings.introdb_skip_mode;
        let danmaku_enabled = base_payload.danmaku_enabled;
        let custom_api_for_task = base_payload.custom_danmu_api_url.clone();
        let dm_query_for_task = Self::resolve_danmaku_query_for_item(&item);
        let (dm_client_for_task, has_ddp_auth_for_task) = self.build_danmaku_client();

        let sync_service_for_ext = self.services.sync_service.clone();
        let sync_en_for_ext = self.app_settings.sync_auto_scrobble;
        let sync_th_for_ext = self.app_settings.sync_threshold_pct;
        let providers_for_ext = Arc::clone(&self.services.providers);
        let rt_for_ext = self.services.runtime.clone();
        let proxy_slot = Arc::clone(&self.services.local_proxy);

        if !in_place && external_mode == "mpv" && !use_external_mpv {
            self.show_toast("未检测到 mpv.exe，已回退内置播放器（可在设置→外部播放器配置路径）");
        } else if !in_place && external_mode == "potplayer" && !use_external_pot {
            self.show_toast("未检测到 PotPlayer，已回退内置播放器（可在设置→外部播放器配置路径）");
        }

        self.services.runtime.spawn(async move {
            // 若命中下一集预加载缓存且未指定特定版本/线路重解析，则免网络等待秒开
            let cached_info = if media_source_id.is_none()
                && resume_override.is_none()
                && requested_quality == PlaybackQuality::Original
            {
                preloaded_slot.lock().ok().and_then(|mut g| {
                    if g.as_ref().is_some_and(|(id, _)| id == &item.id) {
                        g.take().map(|(_, info)| info)
                    } else {
                        None
                    }
                })
            } else {
                None
            };

            let (play_res, skip_res, tp_res) = if let Some(info) = cached_info {
                let (skip_res, tp_res) = tokio::join!(
                    provider.get_intro_segments(&item.id),
                    provider.get_trickplay_info(&item.id),
                );
                (Ok(info), skip_res, tp_res)
            } else {
                tokio::join!(
                    provider.resolve_playback_with_options(
                        &item.id,
                        media_source_id.as_deref(),
                        &resolve_opts,
                    ),
                    provider.get_intro_segments(&item.id),
                    provider.get_trickplay_info(&item.id),
                )
            };

            match play_res {
                Ok(info) => {
                    let resume_sec = resume_override
                        .filter(|&v| v > 0.5)
                        .or_else(|| {
                            history
                                .get_progress(&item.server_id, &item.id)
                                .ok()
                                .flatten()
                                .filter(|&v| v > 1.0)
                        })
                        .unwrap_or(if info.start_position_sec > 1.0 {
                            info.start_position_sec
                        } else {
                            item.position_sec
                        });

                    // M3 外调播放器分支（外部 MPV / PotPlayer + 本地 Header 轻代理）
                    if use_external_mpv
                        && let Some(exe) = detect_mpv_exe(&ext_mpv_custom)
                    {
                        let res = launch_external_mpv(
                            &exe,
                            ExternalLaunchCtx {
                                item: item.clone(),
                                info: info.clone(),
                                title: title.clone(),
                                resume_sec,
                                history: history.clone(),
                                providers: providers_for_ext,
                                sync_service: sync_service_for_ext,
                                sync_enabled: sync_en_for_ext,
                                sync_threshold_pct: sync_th_for_ext,
                                runtime: rt_for_ext,
                            },
                        );
                        if let Ok(mut q) = inbox.lock() {
                            match res {
                                Ok(()) => q.push(AsyncEvent::Toast(format!(
                                    "已外调 MPV 播放「{title}」"
                                ))),
                                Err(e) => q.push(AsyncEvent::Toast(e)),
                            }
                        }
                        return;
                    } else if use_external_pot
                        && let Some(exe) = detect_potplayer_exe(&ext_pot_custom)
                    {
                        let existing = proxy_slot.lock().ok().and_then(|g| g.clone());
                        let proxy = match existing {
                            Some(p) => Some(p),
                            None => match LocalHeaderProxy::start().await {
                                Ok(p) => {
                                    let arc_p = Arc::new(p);
                                    if let Ok(mut g) = proxy_slot.lock() {
                                        *g = Some(Arc::clone(&arc_p));
                                    }
                                    Some(arc_p)
                                }
                                Err(_) => None,
                            },
                        };
                        let res = launch_external_potplayer(
                            &exe,
                            proxy.as_deref(),
                            &info,
                            resume_sec,
                        );
                        if let Ok(mut q) = inbox.lock() {
                            match res {
                                Ok(()) => q.push(AsyncEvent::Toast(format!(
                                    "已外调 PotPlayer 播放「{title}」（已启用 Header 代理）"
                                ))),
                                Err(e) => q.push(AsyncEvent::Toast(e)),
                            }
                        }
                        return;
                    }

                    let mut payload = base_payload;
                    payload.media_url = info.media_url;
                    payload.http_headers = info.http_headers;
                    payload.start_position_sec = resume_sec;
                    payload.media_source_id = info.media_source_id;
                    payload.external_subtitles = info.external_subtitles;
                    payload.playback_quality = info.active_quality;
                    payload.is_transcoding = info.is_transcoding;
                    if requested_quality != PlaybackQuality::Original
                        && !info.is_transcoding
                        && let Ok(mut q) = inbox.lock()
                    {
                        q.push(AsyncEvent::Toast(
                            "当前服务器未开启转码，已自动回退原画直连".to_string(),
                        ));
                    }
                    let mut skip_segments = if server_skip_mode != SkipMarkerMode::Off {
                        skip_res.unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    let mut effective_skip_mode = server_skip_mode;
                    if skip_segments.is_empty()
                        && introdb_skip_mode != SkipMarkerMode::Off
                        && let Ok(cli) =
                            http_pool_for_intro.get_or_build(ProxyMode::System, None, true)
                    {
                        let online_segs = fetch_introdb_segments(
                            &cli,
                            item.tmdb_id.as_deref(),
                            item.imdb_id.as_deref(),
                            item.season_number,
                            item.episode_number,
                        )
                        .await;
                        if !online_segs.is_empty() {
                            skip_segments = online_segs;
                            effective_skip_mode = introdb_skip_mode;
                        }
                    }
                    payload.skip_segments = skip_segments;
                    payload.skip_mode = effective_skip_mode;
                    payload.trickplay = tp_res.unwrap_or(None);

                    if !supervisor.send_playload_for_session(session_id.as_deref(), payload) {
                        return;
                    }

                    // 后台自动拉取弹幕（优先自定义 danmu_api，其次弹弹play v2 签名接口）
                    if danmaku_enabled {
                        let fetched = if let Some(ref api) = custom_api_for_task {
                            match dm_client_for_task
                                .fetch_from_custom_api_query(api, &dm_query_for_task)
                                .await
                            {
                                Ok(p) if !p.comments.is_empty() => Ok(p),
                                Ok(_) if has_ddp_auth_for_task => {
                                    dm_client_for_task
                                        .fetch_from_dandanplay_query(&dm_query_for_task)
                                        .await
                                }
                                Ok(p) => Ok(p),
                                Err(e) if has_ddp_auth_for_task => {
                                    warn!("自定义 danmu_api 未命中，尝试回退弹弹play: {e}");
                                    dm_client_for_task
                                        .fetch_from_dandanplay_query(&dm_query_for_task)
                                        .await
                                }
                                Err(e) => Err(e),
                            }
                        } else {
                            dm_client_for_task
                                .fetch_from_dandanplay_query(&dm_query_for_task)
                                .await
                        };
                        match fetched {
                            Ok(pool) if !pool.comments.is_empty() => {
                                if let Ok(json) = serde_json::to_string(&pool.comments) {
                                    supervisor.send_app_message_for_session(
                                        session_id.as_deref(),
                                        AppToPlayer::DanmakuLoaded {
                                            source_name: pool.source_name,
                                            comments_json: json,
                                            error: None,
                                        },
                                    );
                                }
                            }
                            Ok(_) => {}
                            Err(e) => {
                                warn!("自动拉取弹幕未命中: {e}");
                            }
                        }
                    }
                }
                Err(e) => {
                    warn!("解析播放失败: {e}");
                    if use_builtin {
                        supervisor.abort_session(session_id.as_deref());
                    }
                    if let Ok(mut q) = inbox.lock() {
                        q.push(AsyncEvent::Toast(format!("播放解析失败: {e}")));
                    }
                }
            }
        });
        cx.notify();
    }

    /// 预加载下一集直链并发送轻量 HEAD 预热连接
    pub fn preload_next_episode(&self) {
        let next_idx = self.playback_queue_idx + 1;
        let Some(next_item) = self.playback_queue.get(next_idx).cloned() else {
            return;
        };
        if self
            .app_settings
            .extra_for_server(&next_item.server_id)
            .disable_preload
        {
            return;
        }
        let Some(provider) = self.services.get_provider(&next_item.server_id) else {
            return;
        };
        let slot = Arc::clone(&self.preloaded_next);
        let opts = self.resolve_options_for_server(&next_item.server_id, PlaybackQuality::Original);
        self.services.runtime.spawn(async move {
            if let Ok(info) = provider
                .resolve_playback_with_options(&next_item.id, None, &opts)
                .await
            {
                if let Ok(mut g) = slot.lock() {
                    *g = Some((next_item.id.clone(), info));
                }
            }
        });
    }

    /// 响应播放器在线搜字幕请求
    pub fn handle_search_online_subtitles(&self, _query: String, lang: String) {
        let supervisor = self.services.supervisor.clone();
        let Some(item) = self.playback_queue.get(self.playback_queue_idx).cloned() else {
            supervisor.send_app_message(AppToPlayer::OnlineSubtitlesResult {
                items: Vec::new(),
                error: Some("当前无播放项".into()),
            });
            return;
        };
        let Some(provider) = self.services.get_provider(&item.server_id) else {
            supervisor.send_app_message(AppToPlayer::OnlineSubtitlesResult {
                items: Vec::new(),
                error: Some("未找到服务器连接".into()),
            });
            return;
        };
        self.services.runtime.spawn(async move {
            match provider.search_remote_subtitles(&item.id, &lang).await {
                Ok(items) => {
                    supervisor.send_app_message(AppToPlayer::OnlineSubtitlesResult {
                        items,
                        error: None,
                    });
                }
                Err(e) => {
                    supervisor.send_app_message(AppToPlayer::OnlineSubtitlesResult {
                        items: Vec::new(),
                        error: Some(e.to_string()),
                    });
                }
            }
        });
    }

    /// 响应播放器下载并热加载在线字幕请求
    pub fn handle_download_online_subtitle(&self, sub: OnlineSubtitleItem) {
        let supervisor = self.services.supervisor.clone();
        let Some(item) = self.playback_queue.get(self.playback_queue_idx).cloned() else {
            return;
        };
        let Some(provider) = self.services.get_provider(&item.server_id) else {
            return;
        };
        self.services.runtime.spawn(async move {
            if let Ok(Some(track)) = provider.download_remote_subtitle(&item.id, &sub.id).await {
                supervisor.send_app_message(AppToPlayer::AddExternalSubtitle {
                    path_or_url: track.url,
                    title: track.title,
                    http_headers: track.http_headers,
                });
            }
        });
    }

    /// 响应播放器手动刷新/搜索弹幕请求
    fn resolve_danmaku_query_for_item(item: &MediaItem) -> DanmakuQuery {
        let keyword = item
            .series_name
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| item.title.clone());
        DanmakuQuery {
            keyword,
            season_num: item.season_number.and_then(|n| u32::try_from(n).ok()),
            episode_num: item.episode_number.and_then(|n| u32::try_from(n).ok()),
        }
    }

    fn effective_danmaku_proxy(&self) -> Option<String> {
        match self.app_settings.global_proxy_mode {
            ProxyMode::System => beaver_win32::detect_windows_system_proxy(),
            ProxyMode::Direct | ProxyMode::Custom => None,
        }
    }

    fn build_danmaku_client(&self) -> (DanmakuClient, bool) {
        let app_id = self.app_settings.dandanplay_app_id.trim();
        let app_secret = self
            .services
            .sync_store
            .get_dandanplay_secret()
            .unwrap_or_default();
        let auth = DandanAuth::new(app_id, app_secret);
        let has_auth = auth.is_valid();
        let proxy = self.effective_danmaku_proxy();
        let client = DanmakuClient::with_options(has_auth.then_some(auth), proxy.as_deref());
        (client, has_auth)
    }

    /// 保存弹弹play 开放平台 AppId 与 AppSecret（AppSecret 经 DPAPI 加密落盘）
    pub fn save_dandanplay_credentials(&mut self, cx: &mut Context<Self>) {
        let app_id = self.dandan_appid_input.read(cx).value().trim().to_string();
        let secret = self.dandan_secret_input.read(cx).value().trim().to_string();
        self.app_settings.dandanplay_app_id = app_id;
        if let Err(e) = self.services.sync_store.set_dandanplay_secret(&secret) {
            self.show_toast(format!("保存 AppSecret 失败: {e}"));
            cx.notify();
            return;
        }
        self.save_app_settings(Some("弹弹play 凭证已加密保存"), cx);
    }

    /// 使用当前输入框中的凭证测试弹弹play 官方 API v2 签名连通性
    pub fn test_dandanplay_credentials(&mut self, cx: &mut Context<Self>) {
        let app_id = self.dandan_appid_input.read(cx).value().trim().to_string();
        let secret = self.dandan_secret_input.read(cx).value().trim().to_string();
        let auth = DandanAuth::new(app_id, secret);
        if !auth.is_valid() {
            self.show_toast("请先填写完整的 AppId 与 AppSecret");
            cx.notify();
            return;
        }
        let proxy = self.effective_danmaku_proxy();
        let inbox = Arc::clone(&self.inbox);
        self.show_toast("正在测试弹弹play 签名连接...");
        self.services.runtime.spawn(async move {
            let client = DanmakuClient::with_options(Some(auth), proxy.as_deref());
            let msg = match client.test_dandanplay_connection().await {
                Ok(cnt) => format!("弹弹play 连接成功（示例检索命中 {cnt} 条）"),
                Err(e) => format!("弹弹play 连接失败: {e}"),
            };
            if let Ok(mut q) = inbox.lock() {
                q.push(AsyncEvent::Toast(msg));
            }
        });
        cx.notify();
    }

    /// 测试当前输入框中的自定义 `danmu_api` 地址连通性
    pub fn test_custom_danmu_api(&mut self, cx: &mut Context<Self>) {
        let url = self.danmu_api_input.read(cx).value().trim().to_string();
        if url.is_empty() {
            self.show_toast("请先填写自定义 danmu_api 地址");
            cx.notify();
            return;
        }
        let proxy = self.effective_danmaku_proxy();
        let inbox = Arc::clone(&self.inbox);
        self.show_toast("正在测试 danmu_api 连接...");
        self.services.runtime.spawn(async move {
            let client = DanmakuClient::with_options(None, proxy.as_deref());
            let msg = match client.test_custom_api_connection(&url).await {
                Ok(cnt) => format!("danmu_api 连接成功（示例检索命中 {cnt} 条）"),
                Err(e) => format!("danmu_api 连接失败: {e}"),
            };
            if let Ok(mut q) = inbox.lock() {
                q.push(AsyncEvent::Toast(msg));
            }
        });
        cx.notify();
    }

    pub fn fetch_danmaku_for_player(&self, keyword: String, episode_num: Option<u32>) {
        let supervisor = self.services.supervisor.clone();
        let custom_api = {
            let u = self.app_settings.custom_danmu_api_url.trim();
            if u.is_empty() {
                None
            } else {
                Some(u.to_string())
            }
        };
        let query = if let Some(cur_item) = self.playback_queue.get(self.playback_queue_idx) {
            Self::resolve_danmaku_query_for_item(cur_item)
        } else {
            DanmakuQuery {
                keyword,
                season_num: None,
                episode_num,
            }
        };
        let (client, has_ddp_auth) = self.build_danmaku_client();
        self.services.runtime.spawn(async move {
            let res = if let Some(ref api) = custom_api {
                match client.fetch_from_custom_api_query(api, &query).await {
                    Ok(p) if !p.comments.is_empty() => Ok(p),
                    Ok(_) if has_ddp_auth => client.fetch_from_dandanplay_query(&query).await,
                    Ok(p) => Ok(p),
                    Err(e) if has_ddp_auth => {
                        warn!("自定义 danmu_api 失败，尝试回退弹弹play: {e}");
                        client.fetch_from_dandanplay_query(&query).await
                    }
                    Err(e) => Err(e),
                }
            } else {
                client.fetch_from_dandanplay_query(&query).await
            };
            match res {
                Ok(pool) => {
                    let json = serde_json::to_string(&pool.comments).unwrap_or_else(|_| "[]".into());
                    supervisor.send_app_message(AppToPlayer::DanmakuLoaded {
                        source_name: pool.source_name,
                        comments_json: json,
                        error: None,
                    });
                }
                Err(e) => {
                    supervisor.send_app_message(AppToPlayer::DanmakuLoaded {
                        source_name: "弹幕源".into(),
                        comments_json: "[]".into(),
                        error: Some(e.to_string()),
                    });
                }
            }
        });
    }

    /// 刷新第三方同步账号列表与离线重试队列计数
    pub fn refresh_sync_state(&mut self) {
        self.sync_accounts = self.services.sync_store.list_accounts().unwrap_or_default();
        self.sync_outbox_count = self.services.sync_store.count_outbox().unwrap_or(0);
    }

    /// 媒体库管理：触发服务端全局扫描媒体库
    pub fn scan_server_library_action(&mut self, server_id: &str, cx: &mut Context<Self>) {
        let Some(provider) = self.services.get_provider(server_id) else {
            self.show_toast("未找到对应服务器连接");
            cx.notify();
            return;
        };
        let inbox = Arc::clone(&self.inbox);
        self.show_toast("正在请求服务端扫描媒体库...");
        self.services.runtime.spawn(async move {
            let msg = match provider.refresh_library(None).await {
                Ok(()) => "已触发服务端媒体库扫描任务".to_string(),
                Err(e) => format!("扫描媒体库失败: {e}"),
            };
            if let Ok(mut q) = inbox.lock() {
                q.push(AsyncEvent::Toast(msg));
            }
        });
        cx.notify();
    }

    /// 媒体库管理：刷新单个影片元数据
    #[allow(dead_code)]
    pub fn refresh_item_metadata_action(&mut self, item: &MediaItem, cx: &mut Context<Self>) {
        let Some(provider) = self.services.get_provider(&item.server_id) else {
            self.show_toast("未找到对应服务器连接");
            cx.notify();
            return;
        };
        let iid = item.id.clone();
        let inbox = Arc::clone(&self.inbox);
        self.show_toast("正在请求刷新元数据...");
        self.services.runtime.spawn(async move {
            let msg = match provider.refresh_item_metadata(&iid, false).await {
                Ok(()) => "已触发服务端元数据刷新".to_string(),
                Err(e) => format!("刷新元数据失败: {e}"),
            };
            if let Ok(mut q) = inbox.lock() {
                q.push(AsyncEvent::Toast(msg));
            }
        });
        cx.notify();
    }

    /// 导出密码认证加密备份至 `<data>\backups\beaver_backup.enc.json`
    pub fn export_encrypted_backup(&mut self, cx: &mut Context<Self>) {
        let pass = self.backup_pass_input.read(cx).value().to_string();
        if pass.trim().is_empty() {
            self.show_toast("请先填写备份主密码");
            cx.notify();
            return;
        }
        let bundle = BackupBundle::new(self.app_settings.clone(), self.servers.clone());
        match encrypt_bundle(&bundle, &pass) {
            Ok(env) => {
                let dir = beaver_core::backup_dir();
                let _ = std::fs::create_dir_all(&dir);
                let file = dir.join("beaver_backup.enc.json");
                match serde_json::to_string_pretty(&env)
                    .map_err(|e| e.to_string())
                    .and_then(|s| std::fs::write(&file, s).map_err(|e| e.to_string()))
                {
                    Ok(()) => self.show_toast(format!("已加密导出至 {}", file.display())),
                    Err(e) => self.show_toast(format!("写入备份文件失败: {e}")),
                }
            }
            Err(e) => self.show_toast(format!("加密备份失败: {e}")),
        }
        cx.notify();
    }

    /// 从 `<data>\backups\beaver_backup.enc.json` 解密还原设置与服务器
    pub fn import_encrypted_backup(&mut self, cx: &mut Context<Self>) {
        let pass = self.backup_pass_input.read(cx).value().to_string();
        let file = beaver_core::backup_dir().join("beaver_backup.enc.json");
        let Ok(raw) = std::fs::read_to_string(&file) else {
            self.show_toast("未找到本地加密备份文件 beaver_backup.enc.json");
            cx.notify();
            return;
        };
        let Ok(env) = serde_json::from_str::<EncryptedBackupEnvelope>(&raw) else {
            self.show_toast("备份文件格式损坏");
            cx.notify();
            return;
        };
        match decrypt_bundle(&env, &pass) {
            Ok(bundle) => {
                let srv_count = bundle.servers.len();
                for srv in &bundle.servers {
                    let _ = self.services.server_store.upsert_server(srv);
                }
                if let Ok(mut q) = self.inbox.lock() {
                    q.push(AsyncEvent::BackupRestored {
                        settings: bundle.settings,
                        message: format!("已从本地加密备份还原设置与 {srv_count} 台服务器"),
                    });
                }
            }
            Err(e) => self.show_toast(format!("解密失败: {e}")),
        }
        cx.notify();
    }

    /// 保存 WebDAV 地址 / 用户名 / DPAPI 加密密码
    pub fn save_webdav_config(&mut self, cx: &mut Context<Self>) {
        self.app_settings.webdav_url = self.webdav_url_input.read(cx).value().to_string();
        self.app_settings.webdav_username = self.webdav_user_input.read(cx).value().to_string();
        let pass = self.webdav_pass_input.read(cx).value().to_string();
        let _ = self.services.sync_store.set_webdav_password(&pass);
        self.save_app_settings(Some("WebDAV 配置已保存"), cx);
    }

    /// 上传加密备份至 WebDAV
    pub fn webdav_upload_backup(&mut self, cx: &mut Context<Self>) {
        let master_pass = self.backup_pass_input.read(cx).value().to_string();
        let url = self.webdav_url_input.read(cx).value().to_string();
        let user = self.webdav_user_input.read(cx).value().to_string();
        let dav_pass = self.webdav_pass_input.read(cx).value().to_string();
        if url.trim().is_empty() || master_pass.trim().is_empty() {
            self.show_toast("请填写 WebDAV 地址与备份主密码");
            cx.notify();
            return;
        }
        self.app_settings.webdav_url = url.clone();
        self.app_settings.webdav_username = user.clone();
        let _ = self.services.sync_store.set_webdav_password(&dav_pass);
        let bundle = BackupBundle::new(self.app_settings.clone(), self.servers.clone());
        let env = match encrypt_bundle(&bundle, &master_pass) {
            Ok(e) => e,
            Err(e) => {
                self.show_toast(format!("加密失败: {e}"));
                cx.notify();
                return;
            }
        };
        let inbox = Arc::clone(&self.inbox);
        self.show_toast("正在上传加密备份至 WebDAV...");
        self.services.runtime.spawn(async move {
            let msg = match WebDavClient::new()
                .upload_encrypted_backup(&url, &user, &dav_pass, &env)
                .await
            {
                Ok(target) => format!("已上传加密备份至 {target}"),
                Err(e) => format!("WebDAV 上传失败: {e}"),
            };
            if let Ok(mut q) = inbox.lock() {
                q.push(AsyncEvent::Toast(msg));
            }
        });
        cx.notify();
    }

    /// 从 WebDAV 拉取并解密还原配置与服务器
    pub fn webdav_restore_backup(&mut self, cx: &mut Context<Self>) {
        let master_pass = self.backup_pass_input.read(cx).value().to_string();
        let url = self.webdav_url_input.read(cx).value().to_string();
        let user = self.webdav_user_input.read(cx).value().to_string();
        let dav_pass = self.webdav_pass_input.read(cx).value().to_string();
        if url.trim().is_empty() || master_pass.trim().is_empty() {
            self.show_toast("请填写 WebDAV 地址与备份主密码");
            cx.notify();
            return;
        }
        let server_store = self.services.server_store.clone();
        let inbox = Arc::clone(&self.inbox);
        self.show_toast("正在从 WebDAV 拉取加密备份...");
        self.services.runtime.spawn(async move {
            match WebDavClient::new()
                .download_encrypted_backup(&url, &user, &dav_pass)
                .await
            {
                Ok(env) => match decrypt_bundle(&env, &master_pass) {
                    Ok(bundle) => {
                        let cnt = bundle.servers.len();
                        for srv in &bundle.servers {
                            let _ = server_store.upsert_server(srv);
                        }
                        if let Ok(mut q) = inbox.lock() {
                            q.push(AsyncEvent::BackupRestored {
                                settings: bundle.settings,
                                message: format!("已从 WebDAV 还原设置与 {cnt} 台服务器"),
                            });
                        }
                    }
                    Err(e) => {
                        if let Ok(mut q) = inbox.lock() {
                            q.push(AsyncEvent::Toast(format!("解密失败: {e}")));
                        }
                    }
                },
                Err(e) => {
                    if let Ok(mut q) = inbox.lock() {
                        q.push(AsyncEvent::Toast(format!("WebDAV 拉取失败: {e}")));
                    }
                }
            }
        });
        cx.notify();
    }

    /// 绑定或更新第三方同步账号凭证（经 Windows DPAPI 加密落盘）
    pub fn save_sync_account(&mut self, provider: SyncProviderKind, cx: &mut Context<Self>) {
        let token = self.sync_token_input.read(cx).value().trim().to_string();
        if token.is_empty() {
            self.show_toast("请填写 Access Token");
            cx.notify();
            return;
        }
        let api_key = {
            let v = self.sync_apikey_input.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let custom_endpoint = {
            let v = self.sync_endpoint_input.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let creds = SyncCredentials {
            access_token: token,
            refresh_token: None,
            api_key,
            custom_endpoint,
        };
        match self
            .services
            .sync_store
            .upsert_account(provider, &creds, self.app_settings.sync_auto_scrobble)
        {
            Ok(()) => {
                self.refresh_sync_state();
                self.show_toast(format!("已加密保存 {} 账号", provider.display_name()));
            }
            Err(e) => self.show_toast(format!("保存同步账号失败: {e}")),
        }
        cx.notify();
    }

    pub fn delete_sync_account(&mut self, provider: SyncProviderKind, cx: &mut Context<Self>) {
        let _ = self.services.sync_store.delete_account(provider);
        self.refresh_sync_state();
        self.show_toast(format!("已移除 {} 绑定", provider.display_name()));
        cx.notify();
    }

    pub fn flush_sync_outbox_now(&mut self, cx: &mut Context<Self>) {
        let svc = self.services.sync_service.clone();
        let inbox = Arc::clone(&self.inbox);
        self.show_toast("正在重试离线同步队列...");
        self.services.runtime.spawn(async move {
            let (sent, failed) = svc.flush_outbox().await;
            if let Ok(mut q) = inbox.lock() {
                q.push(AsyncEvent::SyncStateChanged);
                q.push(AsyncEvent::Toast(format!(
                    "离线同步重试完成：成功 {sent} 条，剩余失败 {failed} 条"
                )));
            }
        });
        cx.notify();
    }

    pub fn handle_deep_link(
        &mut self,
        link: BeaverDeepLink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match link {
            BeaverDeepLink::Settings => {
                self.navigate(AppRoute::Servers, cx);
            }
            BeaverDeepLink::Search { query } => {
                self.search_input.update(cx, |s, cx| {
                    s.set_value(&query, window, cx);
                });
                self.navigate(AppRoute::Search, cx);
                self.run_search_now(cx);
            }
            BeaverDeepLink::Detail { server_id, item_id } => {
                let sid = server_id
                    .or_else(|| self.selected_server_id.clone())
                    .unwrap_or_default();
                let mut stub = MediaItem {
                    id: item_id,
                    server_id: sid.clone(),
                    server_name: String::new(),
                    provider_kind: ProviderKind::Emby,
                    title: "深链加载中...".into(),
                    original_title: None,
                    kind: MediaKind::Movie,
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
                    series_id: None,
                    series_name: None,
                    season_number: None,
                    episode_number: None,
                    date_created: None,
                    premiere_date: None,
                    last_played_at: None,
                    extra_sources: Vec::new(),
                };
                if let Some(s) = self.servers.iter().find(|x| x.id == sid) {
                    stub.server_name = s.name.clone();
                    stub.provider_kind = s.kind;
                }
                self.open_detail(stub, cx);
            }
            BeaverDeepLink::Play { server_id, item_id } => {
                let sid = server_id
                    .or_else(|| self.selected_server_id.clone())
                    .unwrap_or_default();
                let stub = MediaItem {
                    id: item_id,
                    server_id: sid,
                    server_name: String::new(),
                    provider_kind: ProviderKind::Emby,
                    title: "深链起播".into(),
                    original_title: None,
                    kind: MediaKind::Movie,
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
                    series_id: None,
                    series_name: None,
                    season_number: None,
                    episode_number: None,
                    date_created: None,
                    premiere_date: None,
                    last_played_at: None,
                    extra_sources: Vec::new(),
                };
                self.launch_item_playback(stub, None, cx);
            }
        }
    }

    pub fn export_crash_diagnostic_bundle(&mut self, cx: &mut Context<Self>) {
        let inbox = Arc::clone(&self.inbox);
        self.show_toast("正在生成本地脱敏诊断包...");
        std::thread::spawn(move || {
            let msg = if let Ok(exe) = std::env::current_exe()
                && let Some(dir) = exe.parent()
            {
                let tool = dir.join("beaver-crash.exe");
                if tool.exists() {
                    use std::os::windows::process::CommandExt;
                    match std::process::Command::new(tool)
                        .arg("--json")
                        .creation_flags(0x0800_0000)
                        .output()
                    {
                        Ok(out) if out.status.success() => {
                            let s = String::from_utf8_lossy(&out.stdout);
                            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&s)
                                && let Some(p) = v.get("output_zip").and_then(|x| x.as_str())
                            {
                                format!("诊断包已导出: {p}")
                            } else {
                                "诊断包已导出至 data\\crashes\\".to_string()
                            }
                        }
                        _ => "导出诊断包失败".to_string(),
                    }
                } else {
                    "未找到诊断工具，请检查程序目录是否完整".to_string()
                }
            } else {
                "无法定位安装目录".to_string()
            };
            if let Ok(mut q) = inbox.lock() {
                q.push(AsyncEvent::Toast(msg));
            }
        });
        cx.notify();
    }

    pub fn check_for_updates_now(&mut self, cx: &mut Context<Self>) {
        let inbox = Arc::clone(&self.inbox);
        self.update_status_msg = Some("正在检查 GitHub Releases...".into());
        std::thread::spawn(move || {
            let msg = if let Ok(exe) = std::env::current_exe()
                && let Some(dir) = exe.parent()
            {
                let tool = dir.join("beaver-updater.exe");
                if tool.exists() {
                    use std::os::windows::process::CommandExt;
                    match std::process::Command::new(tool)
                        .arg("--check-only")
                        .arg("--json")
                        .creation_flags(0x0800_0000)
                        .output()
                    {
                        Ok(out) if out.status.success() => {
                            let s = String::from_utf8_lossy(&out.stdout);
                            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&s) {
                                let has = v
                                    .get("has_update")
                                    .and_then(|x| x.as_bool())
                                    .unwrap_or(false);
                                let latest = v
                                    .get("latest_version")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("unknown");
                                if has {
                                    format!("发现新版本 {latest}，可前往 Releases 下载或运行更新器")
                                } else {
                                    format!("当前已是最新版本 ({latest})")
                                }
                            } else {
                                "更新检查完成".to_string()
                            }
                        }
                        _ => "更新检查未连上 GitHub（当前仓库或网络不可达）".to_string(),
                    }
                } else {
                    "未找到更新组件，请检查程序目录是否完整".to_string()
                }
            } else {
                "无法定位安装目录".to_string()
            };
            if let Ok(mut q) = inbox.lock() {
                q.push(AsyncEvent::Toast(msg));
            }
        });
        cx.notify();
    }

    fn sync_local_favorite_item(&mut self, item: &MediaItem, favorite: bool) {
        if favorite {
            let matches_current_server = self
                .selected_server_id
                .as_deref()
                .is_none_or(|sid| sid == item.server_id);
            if matches_current_server
                && !self
                    .favorite_items
                    .iter()
                    .any(|f| f.id == item.id && f.server_id == item.server_id)
            {
                let mut added = item.clone();
                added.favorite = true;
                Arc::make_mut(&mut self.favorite_items).insert(0, added);
            }
        } else {
            Arc::make_mut(&mut self.favorite_items)
                .retain(|f| !(f.id == item.id && f.server_id == item.server_id));
        }
    }

    pub fn toggle_played(&mut self, item: &MediaItem, cx: &mut Context<Self>) {
        let Some(provider) = self.services.get_provider(&item.server_id) else {
            return;
        };
        let prev = item.played;
        let target = !prev;
        let sid = item.server_id.clone();
        let iid = item.id.clone();
        let inbox = Arc::clone(&self.inbox);
        if let Some(d) = &mut self.detail_data
            && d.item.id == iid
            && d.item.server_id == sid
        {
            d.item.played = target;
        }
        if let AppRoute::Detail { item: route_item } = &mut self.route
            && route_item.id == iid
            && route_item.server_id == sid
        {
            route_item.played = target;
        }
        self.services.runtime.spawn(async move {
            let err_msg = match tokio::time::timeout(
                Duration::from_secs(10),
                provider.toggle_played(&iid, target),
            )
            .await
            {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(format!("更新已看状态失败: {e}")),
                Err(_) => Some("已看状态更新超时，请稍后重试".to_string()),
            };
            if let Some(message) = err_msg
                && let Ok(mut q) = inbox.lock()
            {
                q.push(AsyncEvent::PlayedToggleFailed {
                    server_id: sid,
                    item_id: iid,
                    revert_to: prev,
                    message,
                });
            }
        });
        cx.notify();
    }

    pub fn toggle_favorite(&mut self, item: &MediaItem, cx: &mut Context<Self>) {
        let Some(provider) = self.services.get_provider(&item.server_id) else {
            return;
        };
        let prev = item.favorite;
        let target = !prev;
        let sid = item.server_id.clone();
        let iid = item.id.clone();
        let item_snapshot = item.clone();
        let inbox = Arc::clone(&self.inbox);
        if let Some(d) = &mut self.detail_data
            && d.item.id == iid
            && d.item.server_id == sid
        {
            d.item.favorite = target;
        }
        if let AppRoute::Detail { item: route_item } = &mut self.route
            && route_item.id == iid
            && route_item.server_id == sid
        {
            route_item.favorite = target;
        }
        // 本地同步收藏页列表，避免切换不主动刷新时状态滞后
        self.sync_local_favorite_item(&item_snapshot, target);
        self.services.runtime.spawn(async move {
            let err_msg = match tokio::time::timeout(
                Duration::from_secs(10),
                provider.toggle_favorite(&iid, target),
            )
            .await
            {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(format!("更新收藏状态失败: {e}")),
                Err(_) => Some("收藏操作超时，请稍后重试".to_string()),
            };
            if let Some(message) = err_msg
                && let Ok(mut q) = inbox.lock()
            {
                q.push(AsyncEvent::FavoriteToggleFailed {
                    item: item_snapshot,
                    revert_to: prev,
                    message,
                });
            }
        });
        cx.notify();
    }

    /// 切换跨服聚合搜索开关，并在已有关键词时立即重新检索
    pub fn toggle_search_aggregate(&mut self, cx: &mut Context<Self>) {
        self.search_aggregate = !self.search_aggregate;
        let has_kw = !self.search_input.read(cx).value().trim().is_empty();
        if has_kw {
            self.run_search_now(cx);
        } else {
            cx.notify();
        }
    }

    /// 切换搜索结果类型筛选芯片，并在已有关键词时立即重新检索
    pub fn toggle_search_filter(&mut self, kind: MediaKind, cx: &mut Context<Self>) {
        if let Some(pos) = self.search_filter_kinds.iter().position(|&k| k == kind) {
            self.search_filter_kinds.remove(pos);
        } else {
            self.search_filter_kinds.push(kind);
        }
        let has_kw = !self.search_input.read(cx).value().trim().is_empty();
        if has_kw {
            self.run_search_now(cx);
        } else {
            cx.notify();
        }
    }

    /// 搜索结果点击分流：演职人员进作品列表、合集进媒体库网格、其余进详情页
    pub fn open_search_item(&mut self, item: MediaItem, cx: &mut Context<Self>) {
        match item.kind {
            MediaKind::Person => {
                self.open_person_works(item.server_id, Some(item.id), item.title, cx);
            }
            MediaKind::BoxSet => {
                self.open_library(item.server_id, item.id, item.title, cx);
            }
            _ => {
                self.open_detail(item, cx);
            }
        }
    }

    pub fn run_search_now(&mut self, cx: &mut Context<Self>) {
        let kw = self.search_input.read(cx).value().to_string();
        if kw.trim().is_empty() {
            self.search_req_id = self.search_req_id.wrapping_add(1);
            self.search_results = SearchResults::default();
            self.search_loading = false;
            cx.notify();
            return;
        }
        let providers = if self.search_aggregate {
            self.services.enabled_providers()
        } else {
            match self
                .selected_server_id
                .as_deref()
                .and_then(|sid| self.services.get_provider(sid))
                .map(|p| p as Arc<dyn MediaProvider>)
                .or_else(|| self.services.enabled_providers().into_iter().next())
            {
                Some(p) => vec![p],
                None => Vec::new(),
            }
        };
        if providers.is_empty() {
            self.search_req_id = self.search_req_id.wrapping_add(1);
            self.search_results = SearchResults::default();
            self.search_loading = false;
            cx.notify();
            return;
        }
        self.search_req_id = self.search_req_id.wrapping_add(1);
        let req_id = self.search_req_id;
        let kinds = self.search_filter_kinds.clone();
        self.search_loading = true;
        let inbox = Arc::clone(&self.inbox);
        self.services.runtime.spawn(async move {
            let res = MediaAggregator::global_search_filtered(providers, &kw, &kinds, 24).await;
            if let Ok(mut q) = inbox.lock() {
                q.push(AsyncEvent::SearchDone {
                    req_id,
                    results: res,
                });
            }
        });
        cx.notify();
    }

    /// 统一关闭主页服务器悬浮面板与子菜单
    pub fn close_server_menus(&mut self) {
        self.server_menu_open = false;
        self.server_gear_menu_open = false;
        self.server_gear_sub_open = None;
        self.server_action_menu_id = None;
        self.dropdown_motion.clear_prefix("server:");
    }

    /// 刷新服务器列表面板所需的最近观看日期并清理已删除服务器的扩展偏好
    pub fn refresh_server_panel_metadata(&mut self) {
        self.server_last_watched = self
            .services
            .history_store
            .last_watched_by_server()
            .unwrap_or_default();
        self.item_last_watched = self
            .services
            .history_store
            .last_watched_by_item()
            .unwrap_or_default();
        let valid_ids: std::collections::HashSet<&str> =
            self.servers.iter().map(|s| s.id.as_str()).collect();
        self.app_settings
            .server_extra_prefs
            .retain(|k, _| valid_ids.contains(k.as_str()));
        self.server_media_counts
            .retain(|k, _| valid_ids.contains(k.as_str()));
    }

    pub fn open_add_server_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_server_menus();
        self.srv_form_kind = ProviderKind::Emby;
        self.srv_form_proxy = self.app_settings.global_proxy_mode;
        self.srv_connecting = false;
        self.srv_status_msg = None;
        self.srv_name_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.srv_url_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.srv_port_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.srv_path_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.srv_user_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.srv_pass_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.set_masked(true, window, cx);
        });
        self.srv_proxy_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.active_server_modal = Some(ServerModal::Add);
        cx.notify();
    }

    pub fn open_edit_server_modal(
        &mut self,
        sid: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(srv) = self.servers.iter().find(|s| s.id == sid).cloned() else {
            return;
        };
        self.close_server_menus();
        self.srv_form_kind = srv.kind;
        self.srv_form_proxy = srv.proxy_mode;
        self.srv_connecting = false;
        self.srv_status_msg = None;
        let url = srv
            .active_route()
            .map(|r| r.base_url.clone())
            .unwrap_or_default();
        let (host_url, port_str, path_str) = ServerConfig::split_base_url(&url);
        let proxy = srv.custom_proxy_url.clone().unwrap_or_default();
        self.srv_name_input
            .update(cx, |s, cx| s.set_value(&srv.name, window, cx));
        self.srv_url_input
            .update(cx, |s, cx| s.set_value(&host_url, window, cx));
        self.srv_port_input
            .update(cx, |s, cx| s.set_value(&port_str, window, cx));
        self.srv_path_input
            .update(cx, |s, cx| s.set_value(&path_str, window, cx));
        self.srv_user_input
            .update(cx, |s, cx| s.set_value(&srv.username, window, cx));
        self.srv_pass_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.set_masked(true, window, cx);
        });
        self.srv_proxy_input
            .update(cx, |s, cx| s.set_value(&proxy, window, cx));
        self.active_server_modal = Some(ServerModal::Edit(sid));
        cx.notify();
    }

    pub fn open_rename_server_modal(
        &mut self,
        sid: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(srv) = self.servers.iter().find(|s| s.id == sid).cloned() else {
            return;
        };
        self.close_server_menus();
        self.srv_name_input
            .update(cx, |s, cx| s.set_value(&srv.name, window, cx));
        self.active_server_modal = Some(ServerModal::Rename(sid));
        cx.notify();
    }

    pub fn open_change_password_modal(
        &mut self,
        sid: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(srv) = self.servers.iter().find(|s| s.id == sid).cloned() else {
            return;
        };
        self.close_server_menus();
        self.srv_connecting = false;
        self.srv_status_msg = None;
        self.srv_user_input
            .update(cx, |s, cx| s.set_value(&srv.username, window, cx));
        self.srv_pass_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.set_masked(true, window, cx);
        });
        self.active_server_modal = Some(ServerModal::ChangePassword(sid));
        cx.notify();
    }

    pub fn open_routes_modal(
        &mut self,
        sid: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_server_menus();
        self.editing_proxy_server_id = None;
        self.route_label_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.route_url_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.active_server_modal = Some(ServerModal::Routes(sid));
        cx.notify();
    }

    pub fn open_stats_modal(&mut self, sid: String, cx: &mut Context<Self>) {
        self.close_server_menus();
        self.refresh_server_panel_metadata();
        self.modal_history_items = self
            .services
            .history_store
            .list_recent_for_server(&sid, 100)
            .unwrap_or_default();
        self.active_server_modal = Some(ServerModal::Stats(sid));
        cx.notify();
    }

    pub fn open_history_modal(&mut self, sid: String, cx: &mut Context<Self>) {
        self.close_server_menus();
        self.modal_history_items = self
            .services
            .history_store
            .list_recent_for_server(&sid, 30)
            .unwrap_or_default();
        self.active_server_modal = Some(ServerModal::History(sid));
        cx.notify();
    }

    pub fn open_delete_server_modal(&mut self, sid: String, cx: &mut Context<Self>) {
        self.close_server_menus();
        self.active_server_modal = Some(ServerModal::ConfirmDelete(sid));
        cx.notify();
    }

    pub fn save_server_rename(&mut self, server_id: String, cx: &mut Context<Self>) {
        let new_name = self.srv_name_input.read(cx).value().trim().to_string();
        if new_name.is_empty() {
            self.show_toast("备注名称不能为空");
            cx.notify();
            return;
        }
        if let Err(e) = self.services.server_store.rename_server(&server_id, &new_name) {
            self.show_toast(format!("修改备注失败: {e}"));
        } else {
            self.servers = self.services.reload_providers();
            self.active_server_modal = None;
            self.show_toast(format!("已修改备注为「{new_name}」"));
        }
        cx.notify();
    }

    pub fn save_server_password(&mut self, server_id: String, cx: &mut Context<Self>) {
        let Some(existing) = self.servers.iter().find(|s| s.id == server_id).cloned() else {
            return;
        };
        let user = self.srv_user_input.read(cx).value().trim().to_string();
        let pass = self.srv_pass_input.read(cx).value().to_string();
        if pass.trim().is_empty() {
            self.srv_status_msg = Some("请填写新密码或 API Key".into());
            cx.notify();
            return;
        }
        let Some(active_rt) = existing.active_route().cloned() else {
            self.srv_status_msg = Some("该服务器没有可用线路".into());
            cx.notify();
            return;
        };
        let base_url = ServerConfig::normalize_base_url(&active_rt.base_url);
        let creds = if user.is_empty() {
            ServerCredentials::ApiKey {
                api_key: pass.trim().to_string(),
                user_id: Some(existing.user_id.clone()).filter(|s| !s.is_empty()),
            }
        } else {
            ServerCredentials::Password {
                username: user,
                password: pass,
            }
        };
        self.srv_connecting = true;
        self.srv_status_msg = Some("正在验证新凭证...".into());
        let pool = self.services.http_pool.clone();
        let store = self.services.server_store.clone();
        let inbox = Arc::clone(&self.inbox);
        let server_clone = existing.clone();
        self.services.runtime.spawn(async move {
            let auth_res = match server_clone.kind {
                ProviderKind::Emby => {
                    EmbyProvider::new(server_clone.clone(), base_url, None, pool)
                        .authenticate(&creds)
                        .await
                }
                ProviderKind::Jellyfin => {
                    JellyfinProvider::new(server_clone.clone(), base_url, None, pool)
                        .authenticate(&creds)
                        .await
                }
                ProviderKind::FnOs => {
                    FnosProvider::new(server_clone.clone(), base_url, None, pool)
                        .authenticate(&creds)
                        .await
                }
            };
            let ev = match auth_res {
                Ok(session) => {
                    let mut saved = server_clone;
                    saved.user_id = session.user_id;
                    saved.username = session.username;
                    saved.access_token = session.access_token;
                    match store.upsert_server(&saved) {
                        Ok(_) => AsyncEvent::ServerSaved {
                            message: format!("已更新「{}」登录凭证", saved.name),
                            ok: true,
                        },
                        Err(e) => AsyncEvent::ServerSaved {
                            message: format!("保存数据库失败: {e}"),
                            ok: false,
                        },
                    }
                }
                Err(e) => AsyncEvent::ServerSaved {
                    message: format!("凭证验证失败: {e}"),
                    ok: false,
                },
            };
            if let Ok(mut q) = inbox.lock() {
                q.push(ev);
            }
        });
        cx.notify();
    }

    pub fn save_edited_server(&mut self, server_id: String, cx: &mut Context<Self>) {
        let Some(mut updated) = self.servers.iter().find(|s| s.id == server_id).cloned() else {
            return;
        };
        let name = self.srv_name_input.read(cx).value().trim().to_string();
        let url = self.srv_url_input.read(cx).value().to_string();
        let port = self.srv_port_input.read(cx).value().to_string();
        let path = self.srv_path_input.read(cx).value().to_string();
        let user = self.srv_user_input.read(cx).value().trim().to_string();
        let pass = self.srv_pass_input.read(cx).value().to_string();
        let custom_proxy = self.srv_proxy_input.read(cx).value().trim().to_string();
        let base_url = match ServerConfig::compose_base_url(&url, &port, &path) {
            Ok(u) => u,
            Err(msg) => {
                self.srv_status_msg = Some(msg);
                cx.notify();
                return;
            }
        };
        updated.kind = self.srv_form_kind;
        updated.name = if name.is_empty() {
            format!("{} 服务器", updated.kind.display_name())
        } else {
            name
        };
        updated.username = user.clone();
        updated.proxy_mode = self.srv_form_proxy;
        updated.custom_proxy_url = if custom_proxy.is_empty() {
            None
        } else {
            Some(custom_proxy)
        };
        if let Some(active) = updated.routes.iter_mut().find(|r| r.is_active) {
            active.base_url = base_url.clone();
        } else if let Some(first) = updated.routes.first_mut() {
            first.base_url = base_url.clone();
            first.is_active = true;
        } else {
            updated.routes.push(ServerRoute {
                id: Uuid::new_v4().to_string(),
                server_id: updated.id.clone(),
                label: "主线路".into(),
                base_url: base_url.clone(),
                priority: 0,
                last_latency_ms: None,
                is_active: true,
            });
        }

        // 密码留空则直接保存配置变更，保留原有加密令牌
        if pass.trim().is_empty() {
            if let Err(e) = self.services.server_store.upsert_server(&updated) {
                self.srv_status_msg = Some(format!("保存失败: {e}"));
            } else {
                self.servers = self.services.reload_providers();
                self.active_server_modal = None;
                self.srv_status_msg = None;
                self.show_toast(format!("已保存「{}」修改", updated.name));
                self.refresh_home(cx);
            }
            cx.notify();
            return;
        }

        let creds = if user.is_empty() {
            ServerCredentials::ApiKey {
                api_key: pass.trim().to_string(),
                user_id: Some(updated.user_id.clone()).filter(|s| !s.is_empty()),
            }
        } else {
            ServerCredentials::Password {
                username: user,
                password: pass,
            }
        };
        self.srv_connecting = true;
        self.srv_status_msg = Some("正在认证并保存修改...".into());
        let pool = self.services.http_pool.clone();
        let store = self.services.server_store.clone();
        let inbox = Arc::clone(&self.inbox);
        self.services.runtime.spawn(async move {
            let auth_res = match updated.kind {
                ProviderKind::Emby => {
                    EmbyProvider::new(updated.clone(), base_url, None, pool)
                        .authenticate(&creds)
                        .await
                }
                ProviderKind::Jellyfin => {
                    JellyfinProvider::new(updated.clone(), base_url, None, pool)
                        .authenticate(&creds)
                        .await
                }
                ProviderKind::FnOs => {
                    FnosProvider::new(updated.clone(), base_url, None, pool)
                        .authenticate(&creds)
                        .await
                }
            };
            let ev = match auth_res {
                Ok(session) => {
                    let mut saved = updated;
                    saved.user_id = session.user_id;
                    saved.username = session.username;
                    saved.access_token = session.access_token;
                    match store.upsert_server(&saved) {
                        Ok(_) => AsyncEvent::ServerSaved {
                            message: format!("已更新并保存「{}」", saved.name),
                            ok: true,
                        },
                        Err(e) => AsyncEvent::ServerSaved {
                            message: format!("保存数据库失败: {e}"),
                            ok: false,
                        },
                    }
                }
                Err(e) => AsyncEvent::ServerSaved {
                    message: format!("连接认证失败: {e}"),
                    ok: false,
                },
            };
            if let Ok(mut q) = inbox.lock() {
                q.push(ev);
            }
        });
        cx.notify();
    }

    pub fn confirm_delete_server(&mut self, server_id: String, cx: &mut Context<Self>) {
        if let Err(e) = self.services.server_store.delete_server(&server_id) {
            self.show_toast(format!("删除服务器失败: {e}"));
            cx.notify();
            return;
        }
        self.app_settings.server_extra_prefs.remove(&server_id);
        self.server_media_counts.remove(&server_id);
        self.active_server_modal = None;
        self.save_app_settings(Some("已删除服务器"), cx);
        self.reload_servers_and_home(cx);
        self.refresh_server_panel_metadata();
    }

    pub fn connect_and_save_server(&mut self, cx: &mut Context<Self>) {
        let name = self.srv_name_input.read(cx).value().to_string();
        let url = self.srv_url_input.read(cx).value().to_string();
        let port = self.srv_port_input.read(cx).value().to_string();
        let path = self.srv_path_input.read(cx).value().to_string();
        let user = self.srv_user_input.read(cx).value().to_string();
        let pass = self.srv_pass_input.read(cx).value().to_string();
        let custom_proxy = self.srv_proxy_input.read(cx).value().to_string();
        let kind = self.srv_form_kind;
        let proxy_mode = self.srv_form_proxy;

        let base_url = match ServerConfig::compose_base_url(&url, &port, &path) {
            Ok(u) => u,
            Err(msg) => {
                self.srv_status_msg = Some(msg);
                cx.notify();
                return;
            }
        };

        let server_id = Uuid::new_v4().to_string();
        let auto_name = name.trim().is_empty();
        let fallback_host = {
            let (host_url, _, _) = ServerConfig::split_base_url(&base_url);
            host_url
                .split_once("://")
                .map(|(_, h)| h.to_string())
                .filter(|h| !h.is_empty())
        };
        let server = ServerConfig {
            id: server_id.clone(),
            name: if auto_name {
                fallback_host
                    .clone()
                    .unwrap_or_else(|| format!("{} 服务器", kind.display_name()))
            } else {
                name.trim().to_string()
            },
            kind,
            user_id: String::new(),
            username: user.trim().to_string(),
            access_token: String::new(),
            proxy_mode,
            custom_proxy_url: if custom_proxy.trim().is_empty() {
                None
            } else {
                Some(custom_proxy.trim().to_string())
            },
            sort_order: self.servers.len() as i32,
            enabled: true,
            routes: vec![ServerRoute {
                id: Uuid::new_v4().to_string(),
                server_id: server_id.clone(),
                label: "主线路".into(),
                base_url: base_url.clone(),
                priority: 0,
                last_latency_ms: None,
                is_active: true,
            }],
        };

        let creds = if user.trim().is_empty() {
            ServerCredentials::ApiKey {
                api_key: pass.trim().to_string(),
                user_id: None,
            }
        } else {
            ServerCredentials::Password {
                username: user.trim().to_string(),
                password: pass,
            }
        };

        self.srv_connecting = true;
        self.srv_status_msg = Some("正在认证并测试连接...".into());
        let pool = self.services.http_pool.clone();
        let store = self.services.server_store.clone();
        let inbox = Arc::clone(&self.inbox);

        self.services.runtime.spawn(async move {
            let auth_res = match kind {
                ProviderKind::Emby => {
                    EmbyProvider::new(server.clone(), base_url, None, pool)
                        .authenticate(&creds)
                        .await
                }
                ProviderKind::Jellyfin => {
                    JellyfinProvider::new(server.clone(), base_url, None, pool)
                        .authenticate(&creds)
                        .await
                }
                ProviderKind::FnOs => {
                    FnosProvider::new(server.clone(), base_url, None, pool)
                        .authenticate(&creds)
                        .await
                }
            };

            let ev = match auth_res {
                Ok(session) => {
                    let mut saved = server;
                    if auto_name {
                        if let Some(sname) = session
                            .server_name
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            saved.name = sname.to_string();
                        } else if let Some(h) = fallback_host {
                            saved.name = h;
                        } else {
                            saved.name = format!("{} 服务器", kind.display_name());
                        }
                    }
                    saved.user_id = session.user_id;
                    saved.username = session.username;
                    saved.access_token = session.access_token;
                    match store.upsert_server(&saved) {
                        Ok(_) => AsyncEvent::ServerSaved {
                            message: format!("已连接并加密保存「{}」", saved.name),
                            ok: true,
                        },
                        Err(e) => AsyncEvent::ServerSaved {
                            message: format!("保存数据库失败: {e}"),
                            ok: false,
                        },
                    }
                }
                Err(e) => AsyncEvent::ServerSaved {
                    message: format!("连接认证失败: {e}"),
                    ok: false,
                },
            };
            if let Ok(mut q) = inbox.lock() {
                q.push(ev);
            }
        });
        cx.notify();
    }

    pub fn test_server_routes(&mut self, server_id: &str, cx: &mut Context<Self>) {
        let Some(server) = self.servers.iter().find(|s| s.id == server_id).cloned() else {
            return;
        };
        let pool = self.services.http_pool.clone();
        let store = self.services.server_store.clone();
        let inbox = Arc::clone(&self.inbox);
        self.show_toast(format!("正在并发测速「{}」...", server.name));

        self.services.runtime.spawn(async move {
            let results = RouteLatencyTester::test_routes(&pool, &server, &server.routes).await;
            let mut ok_cnt = 0usize;
            for (rt_id, res) in results {
                match res {
                    Ok(ms) => {
                        ok_cnt += 1;
                        let _ = store.update_route_latency(&rt_id, Some(ms));
                    }
                    Err(_) => {
                        let _ = store.update_route_latency(&rt_id, None);
                    }
                }
            }
            if let Ok(mut q) = inbox.lock() {
                q.push(AsyncEvent::LatencyDone(format!(
                    "测速完成：{ok_cnt}/{} 条线路可用",
                    server.routes.len()
                )));
            }
        });
        cx.notify();
    }

    /// 将字幕样式 5 条滑块同步至当前激活的预设槽位
    pub fn sync_subtitle_sliders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let p = self.app_settings.active_subtitle_preset().normalized();
        self.sub_font_size_slider
            .update(cx, |s, cx| s.set_value(p.font_size as f32, window, cx));
        self.sub_pos_slider
            .update(cx, |s, cx| s.set_value(p.pos as f32, window, cx));
        self.sub_border_size_slider
            .update(cx, |s, cx| s.set_value(p.border_size as f32, window, cx));
        self.sub_shadow_offset_slider
            .update(cx, |s, cx| s.set_value(p.shadow_offset as f32, window, cx));
        self.sub_scale_slider
            .update(cx, |s, cx| s.set_value(p.scale_pct.clamp(50, 250) as f32, window, cx));
        self.subtitle_sliders_dirty = false;
    }

    /// 收集并缓存本机已安装字体（置顶 `sans-serif` 与常见中文字体）
    pub fn ensure_installed_fonts(&mut self, cx: &App) -> Vec<String> {
        if let Some(ref cached) = self.installed_fonts {
            return cached.clone();
        }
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
        self.installed_fonts = Some(out.clone());
        out
    }

    pub fn fmt_sec(sec: f64) -> String {
        let total = sec.max(0.0) as u64;
        format!("{:02}:{:02}", total / 60, total % 60)
    }

    pub fn current_server_kind(&self) -> Option<ProviderKind> {
        if matches!(self.route, AppRoute::Aggregate) {
            return None;
        }
        if let Some(sid) = self.selected_server_id.as_deref()
            && let Some(s) = self.servers.iter().find(|x| x.id == sid)
        {
            return Some(s.kind);
        }
        self.servers.first().map(|s| s.kind)
    }

    pub fn current_server_label(&self) -> String {
        if matches!(self.route, AppRoute::Aggregate) {
            return "全部服务器".to_string();
        }
        if let Some(sid) = self.selected_server_id.as_deref()
            && let Some(s) = self.servers.iter().find(|x| x.id == sid)
        {
            return s.name.clone();
        }
        "Beaver".to_string()
    }
}

impl Render for BeaverAppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.subtitle_sliders_dirty {
            self.sync_subtitle_sliders(window, cx);
        }
        let now = Instant::now();
        let scrolling = self.smooth_scroll.tick(now);
        self.maybe_autoload_more_library(cx);
        let hero_anim = self.hero_motion.tick(now);
        let dropdown_anim = self.dropdown_motion.tick(now);
        let switch_anim = self.switch_motion.tick(now);
        let images_loading = self.services.image_loader.has_inflight();
        let now = Instant::now();
        let hold_spin = match self.refresh_spin_until {
            Some(until) if now < until => true,
            Some(_) => {
                self.refresh_spin_until = None;
                false
            }
            None => false,
        };
        let is_refresh_spinning = self.is_any_route_loading() || hold_spin;
        let spin_phase = self.current_spin_phase();
        let (page_dx, page_dy, page_opacity, page_anim) = self.page_transition.sample(now);

        if scrolling
            || hero_anim
            || is_refresh_spinning
            || page_anim
            || dropdown_anim
            || switch_anim
            || images_loading
        {
            window.request_animation_frame();
        }

        let st = self.services.supervisor.state.lock().unwrap().clone();
        let crashed_banner = if let PlayerSessionStatus::Crashed {
            exit_code,
            resume_position_sec,
            last_title,
        } = &st.status
        {
            let resume_sec = *resume_position_sec as f64;
            Some(
                div()
                    .absolute()
                    .left(px(20.))
                    .right(px(20.))
                    .bottom(px(20.))
                    .px_4()
                    .py_3()
                    .rounded_2xl()
                    .bg(rgba(0x7F1D_1DE6))
                    .border_1()
                    .border_color(rgba(0xF871_7188))
                    .flex()
                    .items_center()
                    .justify_between()
                    .occlude()
                    .child(
                        div().text_xs().text_color(rgba(0xFECB_CBFF)).child(format!(
                            "播放器异常退出 (exit={exit_code:?}) — 「{last_title}」断点已保存于 {}",
                            Self::fmt_sec(resume_sec)
                        )),
                    )
                    .child(
                        Button::new("btn-resume-crash")
                            .primary()
                            .label(format!("从 {} 恢复", Self::fmt_sec(resume_sec)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let last_payload = this
                                    .services
                                    .supervisor
                                    .state
                                    .lock()
                                    .ok()
                                    .and_then(|s| s.last_payload.clone());
                                if let Some(mut payload) = last_payload {
                                    payload.start_position_sec = resume_sec;
                                    this.services.supervisor.launch(payload);
                                } else {
                                    this.show_toast("未找到可恢复的上次播放会话");
                                }
                                cx.notify();
                            })),
                    ),
            )
        } else {
            None
        };

        let toast_bar = self.toast_msg.as_ref().map(|(msg, _)| {
            div()
                .absolute()
                .right(px(24.))
                .bottom(px(20.))
                .px_4()
                .py_2()
                .rounded_full()
                .bg(rgba(0x1E20_2CE8))
                .border_1()
                .border_color(rgba(0xFFFF_FF28))
                .text_xs()
                .text_color(rgba(0xF8FA_FCFF))
                .block_mouse_except_scroll()
                .child(msg.clone())
        });

        let active_route = self.route.clone();
        let is_home = matches!(active_route, AppRoute::Home);
        let is_fav = matches!(active_route, AppRoute::Favorites);
        let is_agg = matches!(active_route, AppRoute::Aggregate);
        let is_search = matches!(active_route, AppRoute::Search);
        let is_settings = matches!(active_route, AppRoute::Servers);
        let is_top_tab = is_home || is_fav || is_agg;

        let body = match &active_route {
            AppRoute::Home => views::home::render_home(self, false, window, cx).into_any_element(),
            AppRoute::Aggregate => {
                views::aggregate::render_aggregate(self, window, cx).into_any_element()
            }
            AppRoute::Favorites => {
                views::favorites::render_favorites(self, window, cx).into_any_element()
            }
            AppRoute::Library {
                server_id,
                library_id,
                library_name,
            } => views::library::render_library(
                self,
                server_id,
                library_id,
                library_name,
                window,
                cx,
            )
            .into_any_element(),
            AppRoute::Detail { item } => {
                views::detail::render_detail(self, item, window, cx).into_any_element()
            }
            AppRoute::Search => views::search::render_search(self, window, cx).into_any_element(),
            AppRoute::Servers => {
                views::servers::render_servers(self, window, cx).into_any_element()
            }
        };

        // Google TV 极简透明顶栏：左侧（返回 + 搜索 + 纯文字导航标签 + 服务器切换胶囊），右侧（刷新 + 设置 + 窗口控制）
        let is_max = if self.main_hwnd != 0 {
            is_window_maximized(self.main_hwnd)
        } else {
            window.is_maximized()
        };
        let scroll_y = self.active_page_scroll_y();
        let raw_t = (scroll_y / 140.0).clamp(0.0, 1.0);
        let scrim_t = raw_t * raw_t * (3.0 - 2.0 * raw_t);
        let peak_a = 0.52 + (0.97 - 0.52) * scrim_t;
        let gamma = 1.25 + (0.78 - 1.25) * scrim_t;
        // 使用 8 段连续余弦采样模拟单层无折痕阴影，消除斜率突变引起的马赫带分界线
        const BANDS: usize = 8;
        let curve = |u: f32| (0.5 * (1.0 + (u * std::f32::consts::PI).cos())).powf(gamma);
        let mut topbar_scroll_scrim = v_flex()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(136.));
        for i in 0..BANDS {
            let u0 = i as f32 / BANDS as f32;
            let u1 = (i + 1) as f32 / BANDS as f32;
            let a0 = peak_a * curve(u0);
            let a1 = peak_a * curve(u1);
            topbar_scroll_scrim = topbar_scroll_scrim.child(
                div().w_full().h(px(17.)).bg(linear_gradient(
                    180.0,
                    linear_color_stop(rgba_canvas_with_alpha(a0), 0.0),
                    linear_color_stop(rgba_canvas_with_alpha(a1), 1.0),
                )),
            );
        }
        let server_label = self.current_server_label();
        let current_server_kind = self.current_server_kind();

        // 主页顶栏「服务器」悬浮面板（设置页隐藏）
        let server_popover = if !is_settings {
            views::server_panel::render_server_popover(self, window, cx)
        } else {
            None
        };
        // 主页居中服务器管理模态弹窗（任意页面均可唤起，例如空状态引导）
        let server_modal = views::server_panel::render_server_modal(self, window, cx);

        let search_btn = floating_circle_btn("top-search", 36.0)
            .child(IconName::Search)
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.navigate(AppRoute::Search, cx);
            }));

        // 左侧导航栏右侧的「服务器」切换胶囊及锚定悬浮面板
        let mut server_switcher = div().relative().ml_2().flex_shrink_0().child(
            floating_pill_btn("top-server-pill")
                .child(
                    img(provider_logo_image(current_server_kind))
                        .w(px(20.))
                        .h(px(20.))
                        .rounded(px(4.))
                        .object_fit(ObjectFit::Contain),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .child(server_label),
                )
                .child(if self.server_menu_open {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronDown
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        let just_closed = this
                            .server_menu_closed_at
                            .is_some_and(|ts| ts.elapsed() < Duration::from_millis(80));
                        if this.server_menu_open {
                            this.close_server_menus();
                            this.server_menu_closed_at = None;
                        } else if just_closed {
                            this.server_menu_closed_at = None;
                        } else {
                            this.refresh_server_panel_metadata();
                            this.server_menu_open = true;
                            this.server_gear_menu_open = false;
                            this.server_gear_sub_open = None;
                            this.server_action_menu_id = None;
                            this.server_menu_closed_at = None;
                            this.dropdown_motion.trigger("server:main", Instant::now());
                        }
                        cx.notify();
                    }),
                ),
        );
        if let Some((offset_y, popover_el)) = server_popover {
            server_switcher = server_switcher.child(
                div().absolute().left_0().bottom_0().w_0().h_0().child(
                    deferred(
                        anchored()
                            .anchor(Anchor::TopLeft)
                            .offset(point(px(0.), px(offset_y)))
                            .snap_to_window_with_margin(px(12.))
                            .child(popover_el),
                    )
                    .with_priority(30),
                ),
            );
        }

        let floating_topbar = h_flex()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(64.))
            .pt(px(14.))
            .pb(px(10.))
            .pl(px(28.))
            .pr(px(24.))
            .items_center()
            .block_mouse_except_scroll()
            // 全顶栏原生拖拽背景层（按钮均带 .occlude() 覆盖其上；禁止调用 stop_propagation，
            // 让 Windows DefWindowProcW 原生接管 HTCAPTION 拖动、贴边分屏与双击最大化/还原）
            .child(
                div()
                    .id("topbar-drag-bg")
                    .absolute()
                    .inset_0()
                    .window_control_area(WindowControlArea::Drag),
            )
            // 左侧：返回（仅子页）+ 搜索圆形图标 + 纯文字导航标签 + 服务器切换胶囊（设置页隐藏）
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .when(!is_top_tab, |d| {
                        d.child(
                            floating_circle_btn("top-back", 36.0)
                                .child(IconName::ArrowLeft)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.go_back(cx);
                                })),
                        )
                    })
                    .when(!is_settings, |d| {
                        d.when(!is_search, |d| d.child(search_btn))
                            .child(
                                h_flex()
                                    .pl_1()
                                    .gap_1()
                                    .items_center()
                                    .child(gtv_nav_tab("tab-home", "为你推荐", is_home).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.navigate(AppRoute::Home, cx);
                                            this.ensure_home_loaded(cx);
                                        }),
                                    ))
                                    .child(gtv_nav_tab("tab-fav", "收藏", is_fav).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.navigate(AppRoute::Favorites, cx);
                                            this.ensure_favorites_loaded(cx);
                                        }),
                                    ))
                                    .child(gtv_nav_tab("tab-agg", "聚合", is_agg).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.navigate(AppRoute::Aggregate, cx);
                                            this.ensure_aggregate_loaded(cx);
                                        }),
                                    )),
                            )
                            .child(server_switcher)
                    }),
            )
            // 中部弹性占位（不加 .occlude() 与 on_mouse_down，透传至 topbar-drag-bg 触发原生拖拽）
            .child(div().id("drag-space-l").flex_1().h_full())
            // 右侧：刷新 + 设置 + 极简窗口控制
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        floating_circle_btn("top-refresh", 36.0)
                            .child(if is_refresh_spinning {
                                loading_ring_spinner(18.0, 2.3, spin_phase).into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(IconName::RefreshCw)
                                    .into_any_element()
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.refresh_current_route(cx);
                            })),
                    )
                    .child(
                        floating_circle_btn("top-settings", 36.0)
                            .child(IconName::Settings)
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.open_settings(None, cx);
                            })),
                    )
                    .child(
                        h_flex()
                            .h(px(36.))
                            .p(px(2.))
                            .gap(px(2.))
                            .rounded_full()
                            .bg(rgba(0x1719_1EC8))
                            .border_1()
                            .border_color(rgba(0xFFFF_FF1E))
                            .items_center()
                            .occlude()
                            .child(
                                win_ctrl_btn("wc-min", IconName::WindowMinimize, false).on_click(
                                    cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        if !minimize_window_native(this.main_hwnd) {
                                            window.minimize_window();
                                        }
                                    }),
                                ),
                            )
                            .child(
                                win_ctrl_btn(
                                    "wc-max",
                                    if is_max {
                                        IconName::WindowRestore
                                    } else {
                                        IconName::WindowMaximize
                                    },
                                    false,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    if !toggle_maximize_window_native(this.main_hwnd) {
                                        window.zoom_window();
                                    }
                                    cx.notify();
                                })),
                            )
                            .child(
                                win_ctrl_btn("wc-close", IconName::WindowClose, true).on_click(
                                    |_, window, cx| {
                                        cx.stop_propagation();
                                        window.remove_window();
                                    },
                                ),
                            ),
                    ),
            );

        // 窗口级鼠标侧键监听（不依赖 hitbox.is_hovered，可穿透 .occlude() 顶栏/弹窗/菜单）
        let nav_view = cx.entity().downgrade();
        let mouse_nav_hook = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let nav_view_down = nav_view.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, _window, cx| {
                    if !phase.capture() {
                        return;
                    }
                    match ev.button {
                        MouseButton::Navigate(NavigationDirection::Back) => {
                            cx.stop_propagation();
                            let _ = nav_view_down.update(cx, |this, cx| {
                                this.handle_mouse_back(cx);
                            });
                        }
                        MouseButton::Navigate(NavigationDirection::Forward) => {
                            cx.stop_propagation();
                            let _ = nav_view_down.update(cx, |this, cx| {
                                this.handle_mouse_forward(cx);
                            });
                        }
                        _ => {}
                    }
                });
            },
        )
        .absolute()
        .w_0()
        .h_0();

        div()
            .id("beaver-root")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgba(CANVAS_BG_RGBA))
            .text_color(rgba(0xE2E8_F0FF))
            .child(mouse_nav_hook)
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                if !this.hero_motion.is_dragging() {
                    return;
                }
                let now = Instant::now();
                let x = f32::from(ev.position.x);
                if ev.pressed_button == Some(MouseButton::Left) {
                    this.hero_motion.update_drag(x, now);
                } else {
                    let count = this.hero_banner_count();
                    let vw = f32::from(window.viewport_size().width).max(640.0);
                    let outcome = this
                        .hero_motion
                        .end_drag(x, count, this.banner_index, vw, now);
                    if let HeroDragOutcome::Switched(next) = outcome {
                        this.banner_index = next;
                        this.reset_banner_timer();
                    }
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseUpEvent, window, cx| {
                    if !this.hero_motion.is_dragging() {
                        return;
                    }
                    let count = this.hero_banner_count();
                    let vw = f32::from(window.viewport_size().width).max(640.0);
                    let outcome = this.hero_motion.end_drag(
                        f32::from(ev.position.x),
                        count,
                        this.banner_index,
                        vw,
                        Instant::now(),
                    );
                    if let HeroDragOutcome::Switched(next) = outcome {
                        this.banner_index = next;
                        this.reset_banner_timer();
                    }
                    cx.notify();
                }),
            )
            .child(if page_anim {
                div()
                    .relative()
                    .size_full()
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .top(px(page_dy))
                            .left(px(page_dx))
                            .w_full()
                            .h_full()
                            .opacity(page_opacity)
                            .child(body),
                    )
                    .into_any_element()
            } else {
                body
            })
            .child(topbar_scroll_scrim)
            .child(floating_topbar)
            .children(server_modal)
            .children(crashed_banner)
            .children(toast_bar)
    }
}

impl BeaverAppView {
    /// 获取媒体库虚拟列表底层的 `ScrollHandle`（用于平滑滚动、滚动条与自动加载）
    pub fn library_base_scroll_handle(&self) -> ScrollHandle {
        self.library_scroll_handle.0.borrow().base_handle.clone()
    }

    /// 获取收藏页虚拟列表底层的 `ScrollHandle`（用于平滑滚动、滚动条与顶栏阴影）
    pub fn favorites_base_scroll_handle(&self) -> ScrollHandle {
        self.favorites_scroll_handle.0.borrow().base_handle.clone()
    }

    /// 媒体库接近底部时自动无感加载下一页
    fn maybe_autoload_more_library(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.route, AppRoute::Library { .. })
            || self.library_loading
            || self.library_items.is_empty()
            || self.library_items.len() >= self.library_total
        {
            return;
        }
        let base = self.library_base_scroll_handle();
        let cur_y = (-f32::from(base.offset().y)).max(0.0);
        let max_y = f32::from(base.max_offset().y).max(0.0);
        if max_y > 10.0 && (max_y - cur_y) <= 760.0 {
            let now = Instant::now();
            let already_spinning = self.is_any_route_loading()
                || self.refresh_spin_until.is_some_and(|until| now < until);
            if !already_spinning {
                self.refresh_spin_started_at = now;
            }
            self.refresh_spin_until = Some(now + Duration::from_millis(650));
            self.reload_current_library(true, cx);
        }
    }

    /// 获取当前加载旋转圆环相位（弧度），确保顶栏与全页加载视图同步旋转
    pub fn current_spin_phase(&self) -> f32 {
        Instant::now()
            .duration_since(self.refresh_spin_started_at)
            .as_secs_f32()
            * std::f32::consts::TAU
            / 0.85
    }

    /// 获取当前海报/封面加载流光相位 `[0.0, 1.0)`
    pub fn current_shimmer_phase(&self) -> f32 {
        (Instant::now()
            .duration_since(self.refresh_spin_started_at)
            .as_secs_f32()
            % 1.45)
            / 1.45
    }

    /// 获取当前活跃页面的纵向滚动距离（像素），用于驱动顶部护航阴影渐变
    fn active_page_scroll_y(&mut self) -> f32 {
        if matches!(self.route, AppRoute::Library { .. }) {
            return (-f32::from(self.library_base_scroll_handle().offset().y)).max(0.0);
        }
        if matches!(self.route, AppRoute::Favorites) {
            return if self.favorite_category_filter.is_some() {
                (-f32::from(self.favorites_base_scroll_handle().offset().y)).max(0.0)
            } else {
                (-f32::from(self.scroll_handle_for("page:favorites").offset().y)).max(0.0)
            };
        }
        let key = match self.route {
            AppRoute::Home => Some("page:home"),
            AppRoute::Aggregate => Some("page:aggregate"),
            AppRoute::Detail { .. } => Some("page:detail"),
            AppRoute::Search => Some("page:search"),
            AppRoute::Servers => Some("page:servers"),
            _ => None,
        };
        key.map(|k| (-f32::from(self.scroll_handle_for(k).offset().y)).max(0.0))
            .unwrap_or(0.0)
    }
}

fn rgba_canvas_with_alpha(alpha: f32) -> Rgba {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
    rgba(0x0E0F_1200 | a)
}

fn dir_total_bytes(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in rd.flatten() {
        let path = entry.path();
        if let Ok(meta) = entry.metadata() {
            if meta.is_dir() {
                total = total.saturating_add(dir_total_bytes(&path));
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

fn gtv_nav_tab(id: impl Into<ElementId>, label: &'static str, active: bool) -> Stateful<Div> {
    let mut d = div()
        .id(id)
        .h(px(34.))
        .px_4()
        .rounded_full()
        .flex()
        .items_center()
        .cursor_pointer()
        .text_sm()
        .occlude()
        .child(label);
    if active {
        d = d
            .font_weight(FontWeight::SEMIBOLD)
            .bg(rgba(GTV_PILL_WHITE_RGBA))
            .text_color(rgba(GTV_INK_DARK_RGBA))
            .hover(|s| s.bg(rgba(0xFFFF_FFFF)));
    } else {
        d = d
            .font_weight(FontWeight::MEDIUM)
            .bg(rgba(0x0000_0000))
            .text_color(rgba(0xF1F3_F4BC))
            .hover(|s| s.bg(rgba(0xFFFF_FF18)).text_color(rgba(0xFFFF_FFFF)));
    }
    d
}

fn win_ctrl_btn(id: impl Into<ElementId>, icon: IconName, danger: bool) -> Stateful<Div> {
    let mut d = div()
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
        d = d.hover(|s| s.bg(rgba(0xE811_23CC)));
    } else {
        d = d.hover(|s| s.bg(rgba(0xFFFF_FF20)));
    }
    d
}
