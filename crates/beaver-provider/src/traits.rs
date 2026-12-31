use async_trait::async_trait;
use beaver_core::{
    AuthSession, ExternalSubtitleTrack, ItemQuery, MediaDetail, MediaItem, MediaKind, MediaLibrary,
    OnlineSubtitleItem, PagedResult, PlaybackInfo, PlaybackResolveOptions, ProgressReport,
    ProviderKind, ServerCredentials, SeriesTree, SkipSegment, TrickplayInfo,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProviderError {
    #[error("网络请求失败: {0}")]
    Net(#[from] beaver_net::NetError),
    #[error("HTTP 请求失败: {0}")]
    Http(#[from] reqwest::Error),
    #[error("服务端返回错误状态 HTTP {status}: {message}")]
    HttpStatus { status: u16, message: String },
    #[error("JSON 解析失败: {0}")]
    Parse(String),
    #[error("认证失败: {0}")]
    Auth(String),
    #[error("当前服务器没有可用线路")]
    NoRoute,
    #[error("功能暂不支持: {0}")]
    Unsupported(String),
}

impl ProviderError {
    /// 判断是否属于可触发备用线路故障转移的瞬时/节点错误
    pub fn is_failover_eligible(&self) -> bool {
        match self {
            Self::Http(e) => e.is_connect() || e.is_timeout() || e.is_request(),
            Self::Net(_) => true,
            Self::HttpStatus { status, .. } => *status >= 500 || *status == 408,
            _ => false,
        }
    }
}

#[async_trait]
pub trait MediaProvider: Send + Sync {
    fn kind(&self) -> ProviderKind;
    fn server_id(&self) -> &str;
    fn server_name(&self) -> &str;

    async fn authenticate(&self, creds: &ServerCredentials) -> Result<AuthSession, ProviderError>;
    async fn ping(&self) -> Result<(), ProviderError>;
    async fn get_libraries(&self) -> Result<Vec<MediaLibrary>, ProviderError>;
    async fn get_resume_items(&self, limit: usize) -> Result<Vec<MediaItem>, ProviderError>;
    async fn get_latest_items(
        &self,
        library_id: &str,
        limit: usize,
    ) -> Result<Vec<MediaItem>, ProviderError>;
    async fn query_items(&self, query: &ItemQuery) -> Result<PagedResult<MediaItem>, ProviderError>;
    async fn search(&self, keyword: &str, limit: usize) -> Result<Vec<MediaItem>, ProviderError>;
    async fn search_filtered(
        &self,
        keyword: &str,
        kinds: &[MediaKind],
        limit: usize,
    ) -> Result<Vec<MediaItem>, ProviderError> {
        let mut items = self.search(keyword, limit).await?;
        if !kinds.is_empty() {
            items.retain(|it| kinds.contains(&it.kind));
        }
        Ok(items)
    }
    async fn get_item_detail(&self, item_id: &str) -> Result<MediaDetail, ProviderError>;
    async fn get_seasons_and_episodes(&self, series_id: &str) -> Result<SeriesTree, ProviderError>;
    async fn resolve_playback(
        &self,
        item_id: &str,
        media_source_id: Option<&str>,
    ) -> Result<PlaybackInfo, ProviderError>;
    async fn resolve_playback_with_options(
        &self,
        item_id: &str,
        media_source_id: Option<&str>,
        _opts: &PlaybackResolveOptions,
    ) -> Result<PlaybackInfo, ProviderError> {
        self.resolve_playback(item_id, media_source_id).await
    }
    async fn report_progress(&self, report: &ProgressReport) -> Result<(), ProviderError>;
    async fn toggle_played(&self, item_id: &str, played: bool) -> Result<(), ProviderError>;
    async fn toggle_favorite(&self, item_id: &str, favorite: bool) -> Result<(), ProviderError>;
    async fn get_intro_segments(&self, item_id: &str) -> Result<Vec<SkipSegment>, ProviderError>;

    async fn search_remote_subtitles(
        &self,
        _item_id: &str,
        _lang: &str,
    ) -> Result<Vec<OnlineSubtitleItem>, ProviderError> {
        Ok(Vec::new())
    }

    async fn download_remote_subtitle(
        &self,
        _item_id: &str,
        _subtitle_id: &str,
    ) -> Result<Option<ExternalSubtitleTrack>, ProviderError> {
        Ok(None)
    }

    async fn get_trickplay_info(
        &self,
        _item_id: &str,
    ) -> Result<Option<TrickplayInfo>, ProviderError> {
        Ok(None)
    }

    // ── M3 媒体库服务端管理操作（飞牛等暂不支持的服务端默认返回 Unsupported） ──

    async fn refresh_library(&self, _library_id: Option<&str>) -> Result<(), ProviderError> {
        Err(ProviderError::Unsupported("当前服务端不支持远程扫描媒体库".into()))
    }

    async fn refresh_item_metadata(
        &self,
        _item_id: &str,
        _replace_all: bool,
    ) -> Result<(), ProviderError> {
        Err(ProviderError::Unsupported("当前服务端不支持远程刷新元数据".into()))
    }

    async fn update_item_overview(
        &self,
        _item_id: &str,
        _title: Option<&str>,
        _overview: Option<&str>,
    ) -> Result<(), ProviderError> {
        Err(ProviderError::Unsupported("当前服务端不支持远程编辑条目信息".into()))
    }

    async fn delete_subtitle(
        &self,
        _item_id: &str,
        _stream_index: i32,
    ) -> Result<(), ProviderError> {
        Err(ProviderError::Unsupported("当前服务端不支持远程删除字幕".into()))
    }
}
