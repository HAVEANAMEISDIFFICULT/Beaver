use async_trait::async_trait;
use beaver_core::{
    AuthSession, ExternalSubtitleTrack, ItemQuery, MediaDetail, MediaItem, MediaKind, MediaLibrary,
    OnlineSubtitleItem, PagedResult, PlaybackInfo, PlaybackResolveOptions, ProgressReport,
    ProviderKind, ServerConfig, ServerCredentials, SeriesTree, SkipSegment, SkipSegmentKind,
    TrickplayInfo,
};
use beaver_net::HttpClientPool;
use serde_json::Value;

use crate::emby_common::EmbyFamilyClient;
use crate::traits::{MediaProvider, ProviderError};

/// Jellyfin API 适配器（独立处理 Authorization 头与 10.10+ MediaSegments API）
pub struct JellyfinProvider {
    inner: EmbyFamilyClient,
}

impl JellyfinProvider {
    pub fn new(
        server: ServerConfig,
        base_url: String,
        route_id: Option<String>,
        pool: HttpClientPool,
    ) -> Self {
        Self {
            inner: EmbyFamilyClient::new(ProviderKind::Jellyfin, server, base_url, route_id, pool),
        }
    }
}

#[async_trait]
impl MediaProvider for JellyfinProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Jellyfin
    }

    fn server_id(&self) -> &str {
        &self.inner.server.id
    }

    fn server_name(&self) -> &str {
        &self.inner.server.name
    }

    async fn authenticate(&self, creds: &ServerCredentials) -> Result<AuthSession, ProviderError> {
        self.inner.authenticate(creds).await
    }

    async fn ping(&self) -> Result<(), ProviderError> {
        self.inner.ping().await
    }

    async fn get_libraries(&self) -> Result<Vec<MediaLibrary>, ProviderError> {
        self.inner.get_libraries().await
    }

    async fn get_resume_items(&self, limit: usize) -> Result<Vec<MediaItem>, ProviderError> {
        self.inner.get_resume_items(limit).await
    }

    async fn get_latest_items(
        &self,
        library_id: &str,
        limit: usize,
    ) -> Result<Vec<MediaItem>, ProviderError> {
        self.inner.get_latest_items(library_id, limit).await
    }

    async fn query_items(&self, query: &ItemQuery) -> Result<PagedResult<MediaItem>, ProviderError> {
        self.inner.query_items(query).await
    }

    async fn search(&self, keyword: &str, limit: usize) -> Result<Vec<MediaItem>, ProviderError> {
        self.inner.search(keyword, limit).await
    }

    async fn search_filtered(
        &self,
        keyword: &str,
        kinds: &[MediaKind],
        limit: usize,
    ) -> Result<Vec<MediaItem>, ProviderError> {
        self.inner.search_filtered(keyword, kinds, limit).await
    }

    async fn get_item_detail(&self, item_id: &str) -> Result<MediaDetail, ProviderError> {
        self.inner.get_item_detail(item_id).await
    }

    async fn get_seasons_and_episodes(&self, series_id: &str) -> Result<SeriesTree, ProviderError> {
        self.inner.get_seasons_and_episodes(series_id).await
    }

    async fn resolve_playback(
        &self,
        item_id: &str,
        media_source_id: Option<&str>,
    ) -> Result<PlaybackInfo, ProviderError> {
        self.inner.resolve_playback(item_id, media_source_id).await
    }

    async fn resolve_playback_with_options(
        &self,
        item_id: &str,
        media_source_id: Option<&str>,
        opts: &PlaybackResolveOptions,
    ) -> Result<PlaybackInfo, ProviderError> {
        self.inner
            .resolve_playback_with_options(item_id, media_source_id, opts)
            .await
    }

    async fn report_progress(&self, report: &ProgressReport) -> Result<(), ProviderError> {
        self.inner.report_progress(report).await
    }

    async fn toggle_played(&self, item_id: &str, played: bool) -> Result<(), ProviderError> {
        self.inner.toggle_played(item_id, played).await
    }

    async fn toggle_favorite(&self, item_id: &str, favorite: bool) -> Result<(), ProviderError> {
        self.inner.toggle_favorite(item_id, favorite).await
    }

    async fn get_intro_segments(&self, item_id: &str) -> Result<Vec<SkipSegment>, ProviderError> {
        // 优先调用 Jellyfin 10.10+ 原生 MediaSegments API
        let seg_path = format!("/MediaSegments/{item_id}?includeSegmentTypes=Intro,Outro");
        if let Ok(val) = self.inner.get_json(&seg_path).await
            && let Some(items) = val.get("Items").and_then(Value::as_array)
        {
            let mut out = Vec::new();
            for it in items {
                let seg_type = it.get("Type").and_then(Value::as_str).unwrap_or("");
                let start = it.get("StartTicks").and_then(Value::as_i64).unwrap_or(0) as f64
                    / 10_000_000.0;
                let end = it.get("EndTicks").and_then(Value::as_i64).unwrap_or(0) as f64
                    / 10_000_000.0;
                let kind = if seg_type.eq_ignore_ascii_case("Outro") {
                    SkipSegmentKind::Outro
                } else {
                    SkipSegmentKind::Intro
                };
                if end > start {
                    out.push(SkipSegment {
                        kind,
                        start_sec: start,
                        end_sec: end,
                    });
                }
            }
            if !out.is_empty() {
                return Ok(out);
            }
        }

        // 回退兼容第三方 Intro Skipper 插件端点
        let skipper_path = format!("/Episode/{item_id}/IntroSkipperSegments");
        if let Ok(val) = self.inner.get_json(&skipper_path).await {
            let mut out = Vec::new();
            for (key, kind) in [("Introduction", SkipSegmentKind::Intro), ("Credits", SkipSegmentKind::Outro)] {
                if let Some(obj) = val.get(key) {
                    let start = obj.get("IntroStart").and_then(Value::as_f64).unwrap_or(0.0);
                    let end = obj.get("IntroEnd").and_then(Value::as_f64).unwrap_or(0.0);
                    if end > start {
                        out.push(SkipSegment {
                            kind,
                            start_sec: start,
                            end_sec: end,
                        });
                    }
                }
            }
            return Ok(out);
        }

        Ok(Vec::new())
    }

    async fn search_remote_subtitles(
        &self,
        item_id: &str,
        lang: &str,
    ) -> Result<Vec<OnlineSubtitleItem>, ProviderError> {
        self.inner.search_remote_subtitles(item_id, lang).await
    }

    async fn download_remote_subtitle(
        &self,
        item_id: &str,
        subtitle_id: &str,
    ) -> Result<Option<ExternalSubtitleTrack>, ProviderError> {
        self.inner
            .download_remote_subtitle(item_id, subtitle_id)
            .await
    }

    async fn get_trickplay_info(
        &self,
        item_id: &str,
    ) -> Result<Option<TrickplayInfo>, ProviderError> {
        self.inner.get_trickplay_info(item_id).await
    }

    async fn refresh_library(&self, library_id: Option<&str>) -> Result<(), ProviderError> {
        self.inner.refresh_library(library_id).await
    }

    async fn refresh_item_metadata(
        &self,
        item_id: &str,
        replace_all: bool,
    ) -> Result<(), ProviderError> {
        self.inner.refresh_item_metadata(item_id, replace_all).await
    }

    async fn update_item_overview(
        &self,
        item_id: &str,
        title: Option<&str>,
        overview: Option<&str>,
    ) -> Result<(), ProviderError> {
        self.inner
            .update_item_overview(item_id, title, overview)
            .await
    }

    async fn delete_subtitle(&self, item_id: &str, stream_index: i32) -> Result<(), ProviderError> {
        self.inner.delete_subtitle(item_id, stream_index).await
    }
}
