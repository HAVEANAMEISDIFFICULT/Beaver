use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use beaver_core::{AppPlaybackPrefs, AppSettings, MediaItem, ServerConfig};
use beaver_net::{HttpClientPool, LocalHeaderProxy};
use beaver_provider::{MediaProvider, RouteSwitchCallback, RoutedProvider};
use beaver_storage::{
    DataDiskCache, Database, HistoryStore, ImageDiskCache, ServerStore, SettingsStore, SyncStore,
    default_data_cache_dir, default_db_path, default_image_cache_dir,
};
use beaver_sync::SyncService;
use beaver_ui_kit::{AccentPalette, PosterImageLoader};

use crate::supervisor::PlayerSupervisor;

/// 双栏设置中心左侧导航分类（对应参考图「通用 / 播放器 / 关于」三组）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    General,
    #[default]
    Library,
    Backup,
    Sync,
    Network,
    PlayerInteraction,
    PlayerConfig,
    PlayerCache,
    SubtitleStyle,
    OnlineSubtitles,
    ExternalPlayer,
    Danmaku,
    About,
}

impl SettingsTab {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::General => "常规",
            Self::Library => "媒体库",
            Self::Backup => "备份与还原",
            Self::Sync => "同步",
            Self::Network => "网络",
            Self::PlayerInteraction => "默认与交互",
            Self::PlayerConfig => "播放配置",
            Self::PlayerCache => "播放缓存",
            Self::SubtitleStyle => "字幕样式",
            Self::OnlineSubtitles => "在线字幕源",
            Self::ExternalPlayer => "外部播放器",
            Self::Danmaku => "弹幕",
            Self::About => "Beaver",
        }
    }

    pub const GENERAL_GROUP: &'static [Self] = &[
        Self::General,
        Self::Library,
        Self::Backup,
        Self::Sync,
        Self::Network,
    ];

    pub const PLAYER_GROUP: &'static [Self] = &[
        Self::PlayerInteraction,
        Self::PlayerConfig,
        Self::PlayerCache,
        Self::SubtitleStyle,
        Self::OnlineSubtitles,
        Self::ExternalPlayer,
        Self::Danmaku,
    ];

    pub const ABOUT_GROUP: &'static [Self] = &[Self::About];
}

/// 主客户端导航路由
#[derive(Debug, Clone, PartialEq)]
pub enum AppRoute {
    Home,
    Favorites,
    Aggregate,
    Library {
        server_id: String,
        library_id: String,
        library_name: String,
    },
    Detail {
        item: MediaItem,
    },
    Search,
    Servers,
}

/// 跨视图共享的核心后端服务集合
#[derive(Clone)]
pub struct AppServices {
    pub _db: Database,
    pub server_store: ServerStore,
    pub history_store: HistoryStore,
    pub settings_store: SettingsStore,
    pub sync_store: SyncStore,
    pub sync_service: SyncService,
    pub local_proxy: Arc<Mutex<Option<Arc<LocalHeaderProxy>>>>,
    pub http_pool: HttpClientPool,
    pub data_cache: Arc<DataDiskCache>,
    pub image_cache: Arc<ImageDiskCache>,
    pub image_loader: PosterImageLoader,
    pub supervisor: PlayerSupervisor,
    pub runtime: tokio::runtime::Handle,
    pub providers: Arc<Mutex<HashMap<String, Arc<RoutedProvider>>>>,
}

impl AppServices {
    pub fn initialize(runtime: tokio::runtime::Handle) -> anyhow::Result<Self> {
        let db = Database::open(&default_db_path())?;
        let server_store = ServerStore::new(db.clone());
        let history_store = HistoryStore::new(db.clone());
        let settings_store = SettingsStore::new(db.clone());
        let sync_store = SyncStore::new(db.clone());
        let sync_service = SyncService::new(sync_store.clone());
        let local_proxy: Arc<Mutex<Option<Arc<LocalHeaderProxy>>>> = Arc::new(Mutex::new(None));
        let http_pool = HttpClientPool::new();
        let data_cache = Arc::new(DataDiskCache::open(default_data_cache_dir())?);
        let image_cache = Arc::new(ImageDiskCache::open(default_image_cache_dir())?);

        // 启动时优先加载 app_settings_v1，缺失时兼容迁移旧 playback_prefs
        let settings = Self::load_initial_settings(&settings_store);
        http_pool.set_request_identity(settings.request_identity);
        let budget_bytes = settings.image_cache_budget_mb.max(64) * 1024 * 1024;
        let img_ttl_days = settings.image_cache_ttl_days;
        let data_ttl_days = settings.data_cache_ttl_days;
        let cache_for_prune = Arc::clone(&image_cache);
        let data_cache_for_prune = Arc::clone(&data_cache);
        runtime.spawn_blocking(move || {
            let _ = cache_for_prune.prune_expired(img_ttl_days);
            let _ = cache_for_prune.prune_to_budget(budget_bytes);
            let _ = data_cache_for_prune.prune_expired(data_ttl_days);
        });

        let image_loader =
            PosterImageLoader::new(Arc::clone(&image_cache), http_pool.clone(), runtime.clone());
        image_loader.set_ttl_days(img_ttl_days);
        let providers: Arc<Mutex<HashMap<String, Arc<RoutedProvider>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let supervisor = PlayerSupervisor::new(
            Some(history_store.clone()),
            Some(Arc::clone(&providers)),
            Some(runtime.clone()),
            Some(sync_service.clone()),
        );
        supervisor.set_sync_prefs(settings.sync_auto_scrobble, settings.sync_threshold_pct);

        let svc = Self {
            _db: db,
            server_store,
            history_store,
            settings_store,
            sync_store,
            sync_service,
            local_proxy,
            http_pool,
            data_cache,
            image_cache,
            image_loader,
            supervisor,
            runtime,
            providers,
        };
        svc.reload_providers();
        Ok(svc)
    }

    pub fn load_initial_settings(settings_store: &SettingsStore) -> AppSettings {
        if let Ok(Some(s)) = settings_store.get_json::<AppSettings>("app_settings_v1") {
            return s;
        }
        let mut migrated = AppSettings::default();
        if let Ok(Some(old)) = settings_store.get_json::<AppPlaybackPrefs>("playback_prefs") {
            migrated.video_backend = old.video_backend;
            migrated.hdr_mode = old.hdr_mode;
            migrated.anime4k_preset = old.anime4k_preset;
            migrated.image_cache_budget_mb = old.image_cache_budget_mb;
        }
        migrated
    }

    pub fn reload_providers(&self) -> Vec<ServerConfig> {
        let servers = self.server_store.list_servers().unwrap_or_default();
        let store_cb = self.server_store.clone();
        let on_switch: RouteSwitchCallback = Arc::new(move |sid, rid| {
            let _ = store_cb.set_active_route(sid, rid);
        });

        if let Ok(mut map) = self.providers.lock() {
            map.clear();
            for s in &servers {
                if s.enabled && !s.routes.is_empty() {
                    let routed = Arc::new(RoutedProvider::new(
                        s.clone(),
                        self.http_pool.clone(),
                        Some(Arc::clone(&on_switch)),
                    ));
                    map.insert(s.id.clone(), routed);
                }
            }
        }
        servers
    }

    pub fn enabled_providers(&self) -> Vec<Arc<dyn MediaProvider>> {
        self.providers
            .lock()
            .map(|m| {
                m.values()
                    .map(|p| Arc::clone(p) as Arc<dyn MediaProvider>)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn get_provider(&self, server_id: &str) -> Option<Arc<RoutedProvider>> {
        self.providers
            .lock()
            .ok()
            .and_then(|m| m.get(server_id).cloned())
    }

    fn proxy_for(&self, server_id: &str) -> (beaver_core::ProxyMode, Option<String>) {
        self.get_provider(server_id)
            .map(|p| {
                let c = p.server_config();
                (c.proxy_mode, c.custom_proxy_url.clone())
            })
            .unwrap_or_default()
    }

    /// 按服务器代理策略获取/触发普通海报或 Logo 下载
    pub fn fetch_image(
        &self,
        url: Option<&str>,
        server_id: &str,
        extract_palette: bool,
    ) -> (Option<PathBuf>, Option<AccentPalette>) {
        let Some(url) = url.filter(|u| !u.is_empty()) else {
            return (None, None);
        };
        let (proxy_mode, custom_proxy) = self.proxy_for(server_id);
        let entry = self.image_loader.request_image(
            url.to_string(),
            proxy_mode,
            custom_proxy,
            extract_palette,
        );
        match entry {
            Some(e) => (Some(e.path), e.palette),
            None => (None, None),
        }
    }

    /// 按服务器代理策略获取预处理后的圆形/圆角演职员头像
    pub fn fetch_cast_avatar(
        &self,
        url: Option<&str>,
        server_id: &str,
        is_circle: bool,
    ) -> Option<PathBuf> {
        let url = url.filter(|u| !u.is_empty())?;
        let (proxy_mode, custom_proxy) = self.proxy_for(server_id);
        self.image_loader
            .request_avatar_image(url.to_string(), proxy_mode, custom_proxy, is_circle)
            .map(|e| e.path)
    }

    /// 判断指定普通图片是否正在异步加载中（用于驱动占位流光）
    pub fn is_image_loading(&self, url: Option<&str>) -> bool {
        url.filter(|u| !u.is_empty())
            .is_some_and(|u| self.image_loader.is_loading(u))
    }

    /// 判断指定演职人员头像是否正在异步加载/裁剪中（用于驱动占位流光）
    pub fn is_avatar_loading(&self, url: Option<&str>, is_circle: bool) -> bool {
        url.filter(|u| !u.is_empty())
            .is_some_and(|u| self.image_loader.is_avatar_loading(u, is_circle))
    }

    /// 获取经过「顶部锐利 → 向下渐进高斯模糊 → 无缝融入底色」处理的通顶 Hero 封面图（备用）
    #[allow(dead_code)]
    pub fn fetch_hero_blurred(
        &self,
        url: Option<&str>,
        server_id: &str,
    ) -> (Option<PathBuf>, Option<AccentPalette>) {
        let Some(url) = url.filter(|u| !u.is_empty()) else {
            return (None, None);
        };
        let (proxy_mode, custom_proxy) = self.proxy_for(server_id);
        let entry =
            self.image_loader
                .request_hero_blurred_image(url.to_string(), proxy_mode, custom_proxy);
        match entry {
            Some(e) => (Some(e.path), e.palette),
            None => (None, None),
        }
    }
}
