use async_trait::async_trait;
use beaver_core::{
    AuthSession, ExternalSubtitleTrack, ItemQuery, MediaDetail, MediaItem, MediaKind, MediaLibrary,
    OnlineSubtitleItem, PagedResult, PlaybackInfo, PlaybackResolveOptions, ProgressReport,
    ProviderKind, ServerConfig, ServerCredentials, SeriesTree, SkipSegment, SkipSegmentKind,
};
use beaver_net::HttpClientPool;

use crate::emby_common::EmbyFamilyClient;
use crate::traits::{MediaProvider, ProviderError};

/// Emby REST API 适配器
pub struct EmbyProvider {
    inner: EmbyFamilyClient,
}

impl EmbyProvider {
    pub fn new(
        server: ServerConfig,
        base_url: String,
        route_id: Option<String>,
        pool: HttpClientPool,
    ) -> Self {
        Self {
            inner: EmbyFamilyClient::new(ProviderKind::Emby, server, base_url, route_id, pool),
        }
    }
}

#[async_trait]
impl MediaProvider for EmbyProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Emby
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
        // Emby 从 Chapters 中识别 Intro/Outro 标记
        let detail = self.inner.get_item_detail(item_id).await?;
        let mut segs = Vec::new();
        for pair in detail.chapters.windows(2) {
            let name = pair[0].name.to_ascii_lowercase();
            if name.contains("intro") || name.contains("片头") || name.contains("op") {
                segs.push(SkipSegment {
                    kind: SkipSegmentKind::Intro,
                    start_sec: pair[0].start_sec,
                    end_sec: pair[1].start_sec,
                });
            } else if name.contains("outro")
                || name.contains("credits")
                || name.contains("片尾")
                || name.contains("ed")
            {
                segs.push(SkipSegment {
                    kind: SkipSegmentKind::Outro,
                    start_sec: pair[0].start_sec,
                    end_sec: detail.item.duration_sec.max(pair[1].start_sec),
                });
            }
        }
        Ok(segs)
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
