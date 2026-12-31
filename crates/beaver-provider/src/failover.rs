use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use beaver_core::{
    AuthSession, ExternalSubtitleTrack, ItemQuery, MediaDetail, MediaItem, MediaKind, MediaLibrary,
    OnlineSubtitleItem, PagedResult, PlaybackInfo, PlaybackResolveOptions, ProgressReport,
    ProviderKind, ServerConfig, ServerCredentials, ServerRoute, SeriesTree, SkipSegment,
    TrickplayInfo,
};
use beaver_net::HttpClientPool;
use tracing::{info, warn};

use crate::emby::EmbyProvider;
use crate::fnos::FnosProvider;
use crate::jellyfin::JellyfinProvider;
use crate::traits::{MediaProvider, ProviderError};

/// 线路自动切换成功后的回调（用于同步回写 SQLite `is_active`）
pub type RouteSwitchCallback = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// 具备多线路优先级排序与自动故障转移能力的 Provider 包装器
pub struct RoutedProvider {
    server: ServerConfig,
    pool: HttpClientPool,
    routes: Mutex<Vec<ServerRoute>>,
    on_route_switched: Option<RouteSwitchCallback>,
}

impl RoutedProvider {
    pub fn new(
        server: ServerConfig,
        pool: HttpClientPool,
        on_route_switched: Option<RouteSwitchCallback>,
    ) -> Self {
        let mut routes = server.routes.clone();
        routes.sort_by_key(|r| {
            (
                !r.is_active,
                r.priority,
                r.last_latency_ms.unwrap_or(u32::MAX),
            )
        });
        Self {
            server,
            pool,
            routes: Mutex::new(routes),
            on_route_switched,
        }
    }

    pub fn server_config(&self) -> &ServerConfig {
        &self.server
    }

    pub fn current_route_id(&self) -> Option<String> {
        self.routes
            .lock()
            .ok()
            .and_then(|rs| rs.first().map(|r| r.id.clone()))
    }

    fn ordered_routes(&self) -> Vec<ServerRoute> {
        self.routes
            .lock()
            .map(|rs| rs.clone())
            .unwrap_or_default()
    }

    fn build_single(&self, route: &ServerRoute) -> Box<dyn MediaProvider> {
        match self.server.kind {
            ProviderKind::Emby => Box::new(EmbyProvider::new(
                self.server.clone(),
                route.base_url.clone(),
                Some(route.id.clone()),
                self.pool.clone(),
            )),
            ProviderKind::Jellyfin => Box::new(JellyfinProvider::new(
                self.server.clone(),
                route.base_url.clone(),
                Some(route.id.clone()),
                self.pool.clone(),
            )),
            ProviderKind::FnOs => Box::new(FnosProvider::new(
                self.server.clone(),
                route.base_url.clone(),
                Some(route.id.clone()),
                self.pool.clone(),
            )),
        }
    }

    fn promote_route(&self, winner_id: &str) {
        let changed = if let Ok(mut rs) = self.routes.lock() {
            if let Some(pos) = rs.iter().position(|r| r.id == winner_id) {
                if pos > 0 {
                    let mut winner = rs.remove(pos);
                    for r in rs.iter_mut() {
                        r.is_active = false;
                    }
                    winner.is_active = true;
                    rs.insert(0, winner);
                    true
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };

        if changed {
            info!(
                "服务器「{}」已自动故障转移至备用线路 route_id={winner_id}",
                self.server.name
            );
            if let Some(cb) = &self.on_route_switched {
                cb(&self.server.id, winner_id);
            }
        }
    }

    async fn run_with_failover<T, F, Fut>(&self, op: F) -> Result<T, ProviderError>
    where
        F: Fn(Box<dyn MediaProvider>) -> Fut,
        Fut: std::future::Future<Output = Result<T, ProviderError>>,
    {
        let routes = self.ordered_routes();
        if routes.is_empty() {
            return Err(ProviderError::NoRoute);
        }

        let mut last_err = None;
        for (idx, route) in routes.iter().enumerate() {
            let provider = self.build_single(route);
            match op(provider).await {
                Ok(val) => {
                    if idx > 0 {
                        self.promote_route(&route.id);
                    }
                    return Ok(val);
                }
                Err(err) => {
                    let can_retry = err.is_failover_eligible() && idx + 1 < routes.len();
                    if can_retry {
                        warn!(
                            "线路「{}」({}) 失败: {err}，尝试切换下一条线路...",
                            route.label, route.base_url
                        );
                        last_err = Some(err);
                        continue;
                    }
                    return Err(err);
                }
            }
        }

        Err(last_err.unwrap_or(ProviderError::NoRoute))
    }
}

#[async_trait]
impl MediaProvider for RoutedProvider {
    fn kind(&self) -> ProviderKind {
        self.server.kind
    }

    fn server_id(&self) -> &str {
        &self.server.id
    }

    fn server_name(&self) -> &str {
        &self.server.name
    }

    async fn authenticate(&self, creds: &ServerCredentials) -> Result<AuthSession, ProviderError> {
        let creds = creds.clone();
        self.run_with_failover(move |p| {
            let creds = creds.clone();
            async move { p.authenticate(&creds).await }
        })
        .await
    }

    async fn ping(&self) -> Result<(), ProviderError> {
        self.run_with_failover(|p| async move { p.ping().await })
            .await
    }

    async fn get_libraries(&self) -> Result<Vec<MediaLibrary>, ProviderError> {
        self.run_with_failover(|p| async move { p.get_libraries().await })
            .await
    }

    async fn get_resume_items(&self, limit: usize) -> Result<Vec<MediaItem>, ProviderError> {
        self.run_with_failover(move |p| async move { p.get_resume_items(limit).await })
            .await
    }

    async fn get_latest_items(
        &self,
        library_id: &str,
        limit: usize,
    ) -> Result<Vec<MediaItem>, ProviderError> {
        let lib = library_id.to_string();
        self.run_with_failover(move |p| {
            let lib = lib.clone();
            async move { p.get_latest_items(&lib, limit).await }
        })
        .await
    }

    async fn query_items(&self, query: &ItemQuery) -> Result<PagedResult<MediaItem>, ProviderError> {
        let q = query.clone();
        self.run_with_failover(move |p| {
            let q = q.clone();
            async move { p.query_items(&q).await }
        })
        .await
    }

    async fn search(&self, keyword: &str, limit: usize) -> Result<Vec<MediaItem>, ProviderError> {
        let kw = keyword.to_string();
        self.run_with_failover(move |p| {
            let kw = kw.clone();
            async move { p.search(&kw, limit).await }
        })
        .await
    }

    async fn search_filtered(
        &self,
        keyword: &str,
        kinds: &[MediaKind],
        limit: usize,
    ) -> Result<Vec<MediaItem>, ProviderError> {
        let kw = keyword.to_string();
        let ks = kinds.to_vec();
        self.run_with_failover(move |p| {
            let kw = kw.clone();
            let ks = ks.clone();
            async move { p.search_filtered(&kw, &ks, limit).await }
        })
        .await
    }

    async fn get_item_detail(&self, item_id: &str) -> Result<MediaDetail, ProviderError> {
        let id = item_id.to_string();
        self.run_with_failover(move |p| {
            let id = id.clone();
            async move { p.get_item_detail(&id).await }
        })
        .await
    }

    async fn get_seasons_and_episodes(&self, series_id: &str) -> Result<SeriesTree, ProviderError> {
        let id = series_id.to_string();
        self.run_with_failover(move |p| {
            let id = id.clone();
            async move { p.get_seasons_and_episodes(&id).await }
        })
        .await
    }

    async fn resolve_playback(
        &self,
        item_id: &str,
        media_source_id: Option<&str>,
    ) -> Result<PlaybackInfo, ProviderError> {
        let id = item_id.to_string();
        let ms = media_source_id.map(str::to_string);
        self.run_with_failover(move |p| {
            let id = id.clone();
            let ms = ms.clone();
            async move { p.resolve_playback(&id, ms.as_deref()).await }
        })
        .await
    }

    async fn resolve_playback_with_options(
        &self,
        item_id: &str,
        media_source_id: Option<&str>,
        opts: &PlaybackResolveOptions,
    ) -> Result<PlaybackInfo, ProviderError> {
        let id = item_id.to_string();
        let ms = media_source_id.map(str::to_string);
        let opts_c = opts.clone();
        self.run_with_failover(move |p| {
            let id = id.clone();
            let ms = ms.clone();
            let opts_c = opts_c.clone();
            async move {
                p.resolve_playback_with_options(&id, ms.as_deref(), &opts_c)
                    .await
            }
        })
        .await
    }

    async fn report_progress(&self, report: &ProgressReport) -> Result<(), ProviderError> {
        let r = report.clone();
        self.run_with_failover(move |p| {
            let r = r.clone();
            async move { p.report_progress(&r).await }
        })
        .await
    }

    async fn toggle_played(&self, item_id: &str, played: bool) -> Result<(), ProviderError> {
        let id = item_id.to_string();
        self.run_with_failover(move |p| {
            let id = id.clone();
            async move { p.toggle_played(&id, played).await }
        })
        .await
    }

    async fn toggle_favorite(&self, item_id: &str, favorite: bool) -> Result<(), ProviderError> {
        let id = item_id.to_string();
        self.run_with_failover(move |p| {
            let id = id.clone();
            async move { p.toggle_favorite(&id, favorite).await }
        })
        .await
    }

    async fn get_intro_segments(&self, item_id: &str) -> Result<Vec<SkipSegment>, ProviderError> {
        let id = item_id.to_string();
        self.run_with_failover(move |p| {
            let id = id.clone();
            async move { p.get_intro_segments(&id).await }
        })
        .await
    }

    async fn search_remote_subtitles(
        &self,
        item_id: &str,
        lang: &str,
    ) -> Result<Vec<OnlineSubtitleItem>, ProviderError> {
        let id = item_id.to_string();
        let l = lang.to_string();
        self.run_with_failover(move |p| {
            let id = id.clone();
            let l = l.clone();
            async move { p.search_remote_subtitles(&id, &l).await }
        })
        .await
    }

    async fn download_remote_subtitle(
        &self,
        item_id: &str,
        subtitle_id: &str,
    ) -> Result<Option<ExternalSubtitleTrack>, ProviderError> {
        let id = item_id.to_string();
        let sid = subtitle_id.to_string();
        self.run_with_failover(move |p| {
            let id = id.clone();
            let sid = sid.clone();
            async move { p.download_remote_subtitle(&id, &sid).await }
        })
        .await
    }

    async fn get_trickplay_info(
        &self,
        item_id: &str,
    ) -> Result<Option<TrickplayInfo>, ProviderError> {
        let id = item_id.to_string();
        self.run_with_failover(move |p| {
            let id = id.clone();
            async move { p.get_trickplay_info(&id).await }
        })
        .await
    }

    async fn refresh_library(&self, library_id: Option<&str>) -> Result<(), ProviderError> {
        let lib = library_id.map(str::to_string);
        self.run_with_failover(move |p| {
            let lib = lib.clone();
            async move { p.refresh_library(lib.as_deref()).await }
        })
        .await
    }

    async fn refresh_item_metadata(
        &self,
        item_id: &str,
        replace_all: bool,
    ) -> Result<(), ProviderError> {
        let id = item_id.to_string();
        self.run_with_failover(move |p| {
            let id = id.clone();
            async move { p.refresh_item_metadata(&id, replace_all).await }
        })
        .await
    }

    async fn update_item_overview(
        &self,
        item_id: &str,
        title: Option<&str>,
        overview: Option<&str>,
    ) -> Result<(), ProviderError> {
        let id = item_id.to_string();
        let t = title.map(str::to_string);
        let o = overview.map(str::to_string);
        self.run_with_failover(move |p| {
            let id = id.clone();
            let t = t.clone();
            let o = o.clone();
            async move { p.update_item_overview(&id, t.as_deref(), o.as_deref()).await }
        })
        .await
    }

    async fn delete_subtitle(&self, item_id: &str, stream_index: i32) -> Result<(), ProviderError> {
        let id = item_id.to_string();
        self.run_with_failover(move |p| {
            let id = id.clone();
            async move { p.delete_subtitle(&id, stream_index).await }
        })
        .await
    }
}
