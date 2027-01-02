use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use beaver_core::{CrossServerSource, ItemQuery, MediaItem, MediaKind, MediaLibrary, ProviderKind};
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::traits::MediaProvider;

const SINGLE_SERVER_TIMEOUT: Duration = Duration::from_secs(12);

/// 聚合首页数据结构
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct HomeFeed {
    pub banners: Vec<MediaItem>,
    pub resume_items: Vec<MediaItem>,
    pub libraries: Vec<MediaLibrary>,
    pub latest_by_library: Vec<(MediaLibrary, Vec<MediaItem>)>,
    /// 单服超时或报错降级警告，绝不阻塞整页展示
    pub warnings: Vec<String>,
}

/// 跨服聚合页中单个服务器的分组数据
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ServerAggregateData {
    pub server_id: String,
    pub server_name: String,
    pub provider_kind: ProviderKind,
    #[serde(default)]
    pub resume_items: Vec<MediaItem>,
    #[serde(default)]
    pub favorite_items: Vec<MediaItem>,
    #[serde(default)]
    pub libraries: Vec<MediaLibrary>,
}

/// 跨服聚合页数据（继续播放 / 收藏 / 媒体库按服务器分组）
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct AggregateFeed {
    #[serde(default)]
    pub servers: Vec<ServerAggregateData>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// 搜索分组结果
#[derive(Debug, Clone)]
pub struct SearchGroup {
    pub server_id: String,
    pub server_name: String,
    pub kind: ProviderKind,
    pub items: Vec<MediaItem>,
}

/// 全局聚合搜索结果
#[derive(Debug, Clone, Default)]
pub struct SearchResults {
    pub merged: Vec<MediaItem>,
    pub groups: Vec<SearchGroup>,
    pub warnings: Vec<String>,
}

/// 多服务器并发聚合调度器（含单服超时熔断与跨服同片聚合去重）
pub struct MediaAggregator;

impl MediaAggregator {
    pub async fn fetch_home(
        providers: Vec<Arc<dyn MediaProvider>>,
        selected_server_id: Option<&str>,
    ) -> HomeFeed {
        let targets: Vec<Arc<dyn MediaProvider>> = if let Some(sid) = selected_server_id {
            providers
                .into_iter()
                .filter(|p| p.server_id() == sid)
                .collect()
        } else {
            providers
        };

        let mut set = JoinSet::new();
        for p in targets {
            set.spawn(async move {
                let sname = p.server_name().to_string();
                let res = timeout(SINGLE_SERVER_TIMEOUT, async {
                    let libs = p.get_libraries().await?;
                    // 并发拉取继续观看与最多 12 个媒体库的最新条目，大幅缩短多库首屏耗时
                    let resume_fut = p.get_resume_items(16);
                    let mut latest_set = JoinSet::new();
                    for (idx, lib) in libs.iter().take(12).cloned().enumerate() {
                        let p_c = Arc::clone(&p);
                        latest_set.spawn(async move {
                            let items = p_c.get_latest_items(&lib.id, 16).await.unwrap_or_default();
                            (idx, lib, items)
                        });
                    }
                    let resume = resume_fut.await.unwrap_or_default();
                    let mut fetched_rows = Vec::new();
                    while let Some(joined) = latest_set.join_next().await {
                        if let Ok((idx, lib, items)) = joined
                            && !items.is_empty()
                        {
                            fetched_rows.push((idx, lib, items));
                        }
                    }
                    fetched_rows.sort_by_key(|(idx, _, _)| *idx);
                    let latest_rows: Vec<_> = fetched_rows
                        .into_iter()
                        .map(|(_, lib, items)| (lib, items))
                        .collect();
                    Ok::<_, crate::traits::ProviderError>((libs, resume, latest_rows))
                })
                .await;
                (sname, res)
            });
        }

        let mut feed = HomeFeed::default();
        while let Some(joined) = set.join_next().await {
            let Ok((sname, res)) = joined else {
                continue;
            };
            match res {
                Ok(Ok((libs, resume, latest_rows))) => {
                    feed.libraries.extend(libs);
                    feed.resume_items.extend(resume);
                    feed.latest_by_library.extend(latest_rows);
                }
                Ok(Err(e)) => {
                    feed.warnings.push(format!("「{sname}」加载失败: {e}"));
                }
                Err(_) => {
                    feed.warnings
                        .push(format!("「{sname}」响应超时（已自动降级熔断）"));
                }
            }
        }

        // 若媒体库数量 ≤ 1 且影片携带 genres，则额外按高频类型自动补齐横向分类行
        if feed.latest_by_library.len() <= 1 {
            let pool_items: Vec<MediaItem> = feed
                .latest_by_library
                .iter()
                .flat_map(|(_, items)| items.iter().cloned())
                .collect();
            let mut by_genre: HashMap<String, Vec<MediaItem>> = HashMap::new();
            for item in &pool_items {
                for g in &item.genres {
                    by_genre.entry(g.clone()).or_default().push(item.clone());
                }
            }
            let mut genre_pairs: Vec<(String, Vec<MediaItem>)> = by_genre
                .into_iter()
                .filter(|(_, list)| list.len() >= 2)
                .collect();
            genre_pairs.sort_by(|a, b| b.1.len().cmp(&a.1.len()));

            for (genre, items) in genre_pairs.into_iter().take(4) {
                let first_srv = items[0].server_id.clone();
                feed.latest_by_library.push((
                    MediaLibrary {
                        id: format!("genre:{genre}"),
                        server_id: first_srv,
                        name: genre,
                        collection_type: "genre".into(),
                        poster_url: None,
                    },
                    items,
                ));
            }
        }

        // 优先从各库轮询挑选带宽屏剧照（backdrop_url）的条目作为顶部轮播 Banner（最多 8 张）
        for (_, items) in &feed.latest_by_library {
            if feed.banners.len() >= 8 {
                break;
            }
            if let Some(it) = items.iter().find(|it| {
                it.backdrop_url.is_some()
                    && !feed
                        .banners
                        .iter()
                        .any(|b| b.id == it.id && b.server_id == it.server_id)
            }) {
                feed.banners.push(it.clone());
            }
        }
        for (_, items) in &feed.latest_by_library {
            for it in items {
                if feed.banners.len() >= 8 {
                    break;
                }
                if !feed
                    .banners
                    .iter()
                    .any(|b| b.id == it.id && b.server_id == it.server_id)
                {
                    feed.banners.push(it.clone());
                }
            }
        }
        if feed.banners.is_empty() {
            feed.banners = feed.resume_items.iter().take(5).cloned().collect();
        }
        feed
    }

    /// 并发拉取所有启用服务器的聚合页分组数据（继续播放 / 收藏 / 媒体库）
    pub async fn fetch_aggregate(providers: Vec<Arc<dyn MediaProvider>>) -> AggregateFeed {
        let mut set = JoinSet::new();
        for (idx, p) in providers.into_iter().enumerate() {
            set.spawn(async move {
                let sid = p.server_id().to_string();
                let sname = p.server_name().to_string();
                let kind = p.kind();
                let fav_query = ItemQuery {
                    only_favorite: true,
                    limit: 120,
                    ..Default::default()
                };
                let res = timeout(SINGLE_SERVER_TIMEOUT, async {
                    tokio::join!(
                        p.get_resume_items(20),
                        p.query_items(&fav_query),
                        p.get_libraries()
                    )
                })
                .await;
                (idx, sid, sname, kind, res)
            });
        }

        let mut rows: Vec<(usize, ServerAggregateData)> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        while let Some(joined) = set.join_next().await {
            let Ok((idx, sid, sname, kind, res)) = joined else {
                continue;
            };
            match res {
                Ok((resume_res, fav_res, libs_res)) => {
                    if resume_res.is_err() && fav_res.is_err() && libs_res.is_err() {
                        warnings.push(format!("「{sname}」聚合数据加载失败"));
                        continue;
                    }
                    let resume_items = resume_res.unwrap_or_default();
                    let favorite_items = fav_res.map(|p| p.items).unwrap_or_default();
                    let libraries = libs_res.unwrap_or_default();
                    rows.push((
                        idx,
                        ServerAggregateData {
                            server_id: sid,
                            server_name: sname,
                            provider_kind: kind,
                            resume_items,
                            favorite_items,
                            libraries,
                        },
                    ));
                }
                Err(_) => {
                    warnings.push(format!("「{sname}」响应超时（已自动降级熔断）"));
                }
            }
        }
        rows.sort_by_key(|(idx, _)| *idx);
        AggregateFeed {
            servers: rows.into_iter().map(|(_, data)| data).collect(),
            warnings,
        }
    }

    /// 并发拉取所有启用（或指定）服务器的已收藏影片
    pub async fn fetch_favorites(
        providers: Vec<Arc<dyn MediaProvider>>,
        selected_server_id: Option<&str>,
        limit_per_server: usize,
    ) -> (Vec<MediaItem>, Vec<String>) {
        let targets: Vec<Arc<dyn MediaProvider>> = if let Some(sid) = selected_server_id {
            providers
                .into_iter()
                .filter(|p| p.server_id() == sid)
                .collect()
        } else {
            providers
        };

        let mut set = JoinSet::new();
        for p in targets {
            set.spawn(async move {
                let sname = p.server_name().to_string();
                let query = ItemQuery {
                    only_favorite: true,
                    limit: limit_per_server,
                    ..Default::default()
                };
                let res = timeout(SINGLE_SERVER_TIMEOUT, p.query_items(&query)).await;
                (sname, res)
            });
        }

        let mut items = Vec::new();
        let mut warnings = Vec::new();
        while let Some(joined) = set.join_next().await {
            let Ok((sname, res)) = joined else {
                continue;
            };
            match res {
                Ok(Ok(paged)) => items.extend(paged.items),
                Ok(Err(e)) => warnings.push(format!("「{sname}」收藏加载失败: {e}")),
                Err(_) => warnings.push(format!("「{sname}」收藏响应超时（已降级）")),
            }
        }
        (items, warnings)
    }

    pub async fn global_search(
        providers: Vec<Arc<dyn MediaProvider>>,
        keyword: &str,
        limit_per_server: usize,
    ) -> SearchResults {
        Self::global_search_filtered(providers, keyword, &[], limit_per_server).await
    }

    /// 跨服并发按多类型筛选搜索（去重键包含 MediaKind 前缀，避免剧集/单集/演职人员冲突）
    pub async fn global_search_filtered(
        providers: Vec<Arc<dyn MediaProvider>>,
        keyword: &str,
        kinds: &[MediaKind],
        limit_per_server: usize,
    ) -> SearchResults {
        let mut results = SearchResults::default();
        if keyword.trim().is_empty() {
            return results;
        }

        let kinds_vec = kinds.to_vec();
        let mut set = JoinSet::new();
        for p in providers {
            let kw = keyword.to_string();
            let ks = kinds_vec.clone();
            set.spawn(async move {
                let sid = p.server_id().to_string();
                let sname = p.server_name().to_string();
                let kind = p.kind();
                let res = timeout(
                    SINGLE_SERVER_TIMEOUT,
                    p.search_filtered(&kw, &ks, limit_per_server),
                )
                .await;
                (sid, sname, kind, res)
            });
        }

        while let Some(joined) = set.join_next().await {
            let Ok((sid, sname, kind, res)) = joined else {
                continue;
            };
            match res {
                Ok(Ok(items)) => {
                    if !items.is_empty() {
                        results.groups.push(SearchGroup {
                            server_id: sid,
                            server_name: sname,
                            kind,
                            items,
                        });
                    }
                }
                Ok(Err(e)) => {
                    results.warnings.push(format!("「{sname}」搜索失败: {e}"));
                }
                Err(_) => {
                    results
                        .warnings
                        .push(format!("「{sname}」搜索超时（已自动降级）"));
                }
            }
        }

        // 基于 (MediaKind, TMDB ID / IMDB ID) 跨服合并同片入口，防止剧集/单集/人物互相碰撞
        let mut dedup_map: HashMap<String, usize> = HashMap::new();
        for group in &results.groups {
            for item in &group.items {
                let key = item
                    .tmdb_id
                    .as_ref()
                    .filter(|s| !s.is_empty())
                    .map(|id| format!("{:?}:tmdb:{id}", item.kind))
                    .or_else(|| {
                        item.imdb_id
                            .as_ref()
                            .filter(|s| !s.is_empty())
                            .map(|id| format!("{:?}:imdb:{id}", item.kind))
                    });

                if let Some(ref k) = key
                    && let Some(&existing_idx) = dedup_map.get(k)
                {
                    let existing = &mut results.merged[existing_idx];
                    existing.extra_sources.push(CrossServerSource {
                        server_id: item.server_id.clone(),
                        server_name: item.server_name.clone(),
                        provider_kind: item.provider_kind,
                        item_id: item.id.clone(),
                        resolution_tag: item.resolution_tag.clone(),
                    });
                    continue;
                }

                let idx = results.merged.len();
                if let Some(k) = key {
                    dedup_map.insert(k, idx);
                }
                results.merged.push(item.clone());
            }
        }
        results
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use beaver_core::{
        AuthSession, MediaDetail, PagedResult, PlaybackInfo, ProgressReport, ServerCredentials,
        SeriesTree, SkipSegment,
    };

    struct StubSearchProvider {
        id: String,
        items: Vec<MediaItem>,
    }

    #[async_trait]
    impl MediaProvider for StubSearchProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Emby
        }
        fn server_id(&self) -> &str {
            &self.id
        }
        fn server_name(&self) -> &str {
            &self.id
        }
        async fn authenticate(
            &self,
            _creds: &ServerCredentials,
        ) -> Result<AuthSession, crate::traits::ProviderError> {
            unimplemented!()
        }
        async fn ping(&self) -> Result<(), crate::traits::ProviderError> {
            Ok(())
        }
        async fn get_libraries(&self) -> Result<Vec<MediaLibrary>, crate::traits::ProviderError> {
            Ok(Vec::new())
        }
        async fn get_resume_items(
            &self,
            _limit: usize,
        ) -> Result<Vec<MediaItem>, crate::traits::ProviderError> {
            Ok(Vec::new())
        }
        async fn get_latest_items(
            &self,
            _library_id: &str,
            _limit: usize,
        ) -> Result<Vec<MediaItem>, crate::traits::ProviderError> {
            Ok(Vec::new())
        }
        async fn query_items(
            &self,
            _query: &ItemQuery,
        ) -> Result<PagedResult<MediaItem>, crate::traits::ProviderError> {
            Ok(PagedResult {
                items: Vec::new(),
                total_count: 0,
            })
        }
        async fn search(
            &self,
            _keyword: &str,
            _limit: usize,
        ) -> Result<Vec<MediaItem>, crate::traits::ProviderError> {
            Ok(self.items.clone())
        }
        async fn get_item_detail(
            &self,
            _item_id: &str,
        ) -> Result<MediaDetail, crate::traits::ProviderError> {
            unimplemented!()
        }
        async fn get_seasons_and_episodes(
            &self,
            _series_id: &str,
        ) -> Result<SeriesTree, crate::traits::ProviderError> {
            unimplemented!()
        }
        async fn resolve_playback(
            &self,
            _item_id: &str,
            _media_source_id: Option<&str>,
        ) -> Result<PlaybackInfo, crate::traits::ProviderError> {
            unimplemented!()
        }
        async fn report_progress(
            &self,
            _report: &ProgressReport,
        ) -> Result<(), crate::traits::ProviderError> {
            Ok(())
        }
        async fn toggle_played(
            &self,
            _item_id: &str,
            _played: bool,
        ) -> Result<(), crate::traits::ProviderError> {
            Ok(())
        }
        async fn toggle_favorite(
            &self,
            _item_id: &str,
            _favorite: bool,
        ) -> Result<(), crate::traits::ProviderError> {
            Ok(())
        }
        async fn get_intro_segments(
            &self,
            _item_id: &str,
        ) -> Result<Vec<SkipSegment>, crate::traits::ProviderError> {
            Ok(Vec::new())
        }
    }

    fn make_item(id: &str, server: &str, kind: MediaKind, tmdb: Option<&str>) -> MediaItem {
        MediaItem {
            id: id.into(),
            server_id: server.into(),
            server_name: server.into(),
            provider_kind: ProviderKind::Emby,
            title: id.into(),
            original_title: None,
            kind,
            year: None,
            community_rating: None,
            overview: String::new(),
            poster_url: None,
            backdrop_url: None,
            still_url: None,
            logo_url: None,
            official_rating: None,
            genres: Vec::new(),
            tmdb_id: tmdb.map(str::to_string),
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
        }
    }

    #[test]
    fn search_filter_kinds_order_and_labels() {
        let labels: Vec<&str> = MediaKind::SEARCH_FILTER_KINDS
            .iter()
            .map(|k| k.search_filter_label())
            .collect();
        assert_eq!(labels, vec!["电影", "剧", "集", "视频", "频道", "合集", "演职人员"]);
    }

    #[tokio::test]
    async fn global_search_filtered_filters_and_avoids_cross_kind_tmdb_collision() {
        let p1: Arc<dyn MediaProvider> = Arc::new(StubSearchProvider {
            id: "s1".into(),
            items: vec![
                make_item("ep1", "s1", MediaKind::Episode, Some("999")),
                make_item("ser1", "s1", MediaKind::Series, Some("999")),
                make_item("mov1", "s1", MediaKind::Movie, Some("100")),
                make_item("per1", "s1", MediaKind::Person, Some("999")),
            ],
        });
        let p2: Arc<dyn MediaProvider> = Arc::new(StubSearchProvider {
            id: "s2".into(),
            items: vec![make_item("ser2", "s2", MediaKind::Series, Some("999"))],
        });

        let res = MediaAggregator::global_search_filtered(
            vec![p1, p2],
            "test",
            &[MediaKind::Series, MediaKind::Episode, MediaKind::Person],
            10,
        )
        .await;

        assert_eq!(res.merged.len(), 3);
        let ser = res
            .merged
            .iter()
            .find(|i| i.kind == MediaKind::Series)
            .expect("should keep series");
        assert_eq!(ser.extra_sources.len(), 1);
        assert!(res.merged.iter().any(|i| i.kind == MediaKind::Episode));
        assert!(res.merged.iter().any(|i| i.kind == MediaKind::Person));
        assert!(!res.merged.iter().any(|i| i.kind == MediaKind::Movie));
    }

    struct StubAggregateProvider {
        id: String,
        name: String,
        fail_all: bool,
        resume: Vec<MediaItem>,
        favorites: Vec<MediaItem>,
        libraries: Vec<MediaLibrary>,
    }

    #[async_trait]
    impl MediaProvider for StubAggregateProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Emby
        }
        fn server_id(&self) -> &str {
            &self.id
        }
        fn server_name(&self) -> &str {
            &self.name
        }
        async fn authenticate(
            &self,
            _creds: &ServerCredentials,
        ) -> Result<AuthSession, crate::traits::ProviderError> {
            unimplemented!()
        }
        async fn ping(&self) -> Result<(), crate::traits::ProviderError> {
            Ok(())
        }
        async fn get_libraries(&self) -> Result<Vec<MediaLibrary>, crate::traits::ProviderError> {
            if self.fail_all {
                return Err(crate::traits::ProviderError::Parse("boom".into()));
            }
            Ok(self.libraries.clone())
        }
        async fn get_resume_items(
            &self,
            _limit: usize,
        ) -> Result<Vec<MediaItem>, crate::traits::ProviderError> {
            if self.fail_all {
                return Err(crate::traits::ProviderError::Parse("boom".into()));
            }
            Ok(self.resume.clone())
        }
        async fn get_latest_items(
            &self,
            _library_id: &str,
            _limit: usize,
        ) -> Result<Vec<MediaItem>, crate::traits::ProviderError> {
            Ok(Vec::new())
        }
        async fn query_items(
            &self,
            _query: &ItemQuery,
        ) -> Result<PagedResult<MediaItem>, crate::traits::ProviderError> {
            if self.fail_all {
                return Err(crate::traits::ProviderError::Parse("boom".into()));
            }
            Ok(PagedResult {
                items: self.favorites.clone(),
                total_count: self.favorites.len(),
            })
        }
        async fn search(
            &self,
            _keyword: &str,
            _limit: usize,
        ) -> Result<Vec<MediaItem>, crate::traits::ProviderError> {
            Ok(Vec::new())
        }
        async fn get_item_detail(
            &self,
            _item_id: &str,
        ) -> Result<MediaDetail, crate::traits::ProviderError> {
            unimplemented!()
        }
        async fn get_seasons_and_episodes(
            &self,
            _series_id: &str,
        ) -> Result<SeriesTree, crate::traits::ProviderError> {
            unimplemented!()
        }
        async fn resolve_playback(
            &self,
            _item_id: &str,
            _media_source_id: Option<&str>,
        ) -> Result<PlaybackInfo, crate::traits::ProviderError> {
            unimplemented!()
        }
        async fn report_progress(
            &self,
            _report: &ProgressReport,
        ) -> Result<(), crate::traits::ProviderError> {
            Ok(())
        }
        async fn toggle_played(
            &self,
            _item_id: &str,
            _played: bool,
        ) -> Result<(), crate::traits::ProviderError> {
            Ok(())
        }
        async fn toggle_favorite(
            &self,
            _item_id: &str,
            _favorite: bool,
        ) -> Result<(), crate::traits::ProviderError> {
            Ok(())
        }
        async fn get_intro_segments(
            &self,
            _item_id: &str,
        ) -> Result<Vec<SkipSegment>, crate::traits::ProviderError> {
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn fetch_aggregate_groups_per_server_and_isolates_failure() {
        let p1: Arc<dyn MediaProvider> = Arc::new(StubAggregateProvider {
            id: "s1".into(),
            name: "主力服".into(),
            fail_all: false,
            resume: vec![make_item("r1", "s1", MediaKind::Episode, None)],
            favorites: vec![
                make_item("fm1", "s1", MediaKind::Movie, None),
                make_item("fs1", "s1", MediaKind::Series, None),
            ],
            libraries: vec![MediaLibrary {
                id: "lib1".into(),
                server_id: "s1".into(),
                name: "电影".into(),
                collection_type: "movies".into(),
                poster_url: None,
            }],
        });
        let p2: Arc<dyn MediaProvider> = Arc::new(StubAggregateProvider {
            id: "s2".into(),
            name: "故障服".into(),
            fail_all: true,
            resume: Vec::new(),
            favorites: Vec::new(),
            libraries: Vec::new(),
        });

        let feed = MediaAggregator::fetch_aggregate(vec![p1, p2]).await;
        assert_eq!(feed.servers.len(), 1);
        assert_eq!(feed.servers[0].server_id, "s1");
        assert_eq!(feed.servers[0].resume_items.len(), 1);
        assert_eq!(feed.servers[0].favorite_items.len(), 2);
        assert_eq!(feed.servers[0].libraries.len(), 1);
        assert_eq!(feed.warnings.len(), 1);
        assert!(feed.warnings[0].contains("故障服"));
    }
}
