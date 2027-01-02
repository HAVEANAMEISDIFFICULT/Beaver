use beaver_core::{
    AuthSession, ChapterInfo, ExternalLinkInfo, ExternalSubtitleTrack, GalleryImageInfo, ItemQuery,
    MediaDetail, MediaItem, MediaKind, MediaLibrary, MediaSourceInfo, MediaStreamInfo,
    OnlineSubtitleItem, PagedResult, PersonInfo, PlaybackInfo, PlaybackQuality,
    PlaybackResolveOptions, ProgressReport, ProviderKind, SeasonInfo, ServerConfig,
    ServerCredentials, SeriesTree, TrickplayInfo,
};
use beaver_net::{HttpClientPool, StrmResolver};
use reqwest::Client;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::traits::ProviderError;

const TICKS_PER_SEC: f64 = 10_000_000.0;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EmbyItemDto {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    original_title: Option<String>,
    #[serde(rename = "Type", default)]
    item_type: String,
    collection_type: Option<String>,
    production_year: Option<i32>,
    premiere_date: Option<String>,
    community_rating: Option<f32>,
    critic_rating: Option<f32>,
    official_rating: Option<String>,
    overview: Option<String>,
    tagline: Option<String>,
    run_time_ticks: Option<i64>,
    user_data: Option<EmbyUserDataDto>,
    provider_ids: Option<std::collections::HashMap<String, String>>,
    image_tags: Option<std::collections::HashMap<String, String>>,
    backdrop_image_tags: Option<Vec<String>>,
    parent_logo_item_id: Option<String>,
    parent_logo_image_tag: Option<String>,
    parent_backdrop_item_id: Option<String>,
    parent_backdrop_image_tags: Option<Vec<String>>,
    parent_thumb_item_id: Option<String>,
    parent_thumb_image_tag: Option<String>,
    series_primary_image_tag: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default)]
    studios: Vec<EmbyNamedDto>,
    #[serde(default)]
    people: Vec<EmbyPersonDto>,
    #[serde(default)]
    media_sources: Vec<EmbyMediaSourceDto>,
    #[serde(default)]
    chapters: Vec<EmbyChapterDto>,
    series_id: Option<String>,
    series_name: Option<String>,
    parent_index_number: Option<i32>,
    index_number: Option<i32>,
    child_count: Option<usize>,
    #[serde(default)]
    taglines: Vec<String>,
    date_created: Option<String>,
    #[serde(default)]
    external_urls: Vec<EmbyExternalUrlDto>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EmbyExternalUrlDto {
    #[serde(default)]
    name: String,
    #[serde(default)]
    url: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EmbyUserDataDto {
    playback_position_ticks: Option<i64>,
    played: Option<bool>,
    is_favorite: Option<bool>,
    last_played_date: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EmbyNamedDto {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EmbyPersonDto {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    role: String,
    #[serde(rename = "Type", default)]
    kind: String,
    #[serde(default)]
    primary_image_tag: Option<String>,
    #[serde(default)]
    image_tags: Option<std::collections::HashMap<String, String>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EmbyChapterDto {
    #[serde(default)]
    name: String,
    start_position_ticks: Option<i64>,
    image_tag: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EmbyMediaSourceDto {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    container: String,
    size: Option<u64>,
    bitrate: Option<u64>,
    protocol: Option<String>,
    path: Option<String>,
    direct_stream_url: Option<String>,
    transcoding_url: Option<String>,
    #[serde(default)]
    is_remote: bool,
    #[serde(default)]
    media_streams: Vec<EmbyMediaStreamDto>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EmbyMediaStreamDto {
    #[serde(default)]
    index: i32,
    #[serde(rename = "Type", default)]
    kind: String,
    #[serde(default)]
    codec: String,
    language: Option<String>,
    display_language: Option<String>,
    title: Option<String>,
    display_title: Option<String>,
    bit_rate: Option<u64>,
    bit_depth: Option<u32>,
    pixel_format: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    aspect_ratio: Option<String>,
    average_frame_rate: Option<f32>,
    real_frame_rate: Option<f32>,
    channels: Option<u32>,
    sample_rate: Option<u32>,
    video_range: Option<String>,
    video_range_type: Option<String>,
    #[serde(default)]
    is_external: bool,
    #[serde(default)]
    is_default: bool,
    delivery_url: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EmbyItemsResponse {
    #[serde(default)]
    items: Vec<EmbyItemDto>,
    #[serde(default)]
    total_record_count: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EmbyPlaybackInfoResponse {
    #[serde(default)]
    play_session_id: Option<String>,
    #[serde(default)]
    media_sources: Vec<EmbyMediaSourceDto>,
}

/// Emby 与 Jellyfin 共享的底层请求构建与 DTO 转换辅助模块
pub struct EmbyFamilyClient {
    pub kind: ProviderKind,
    pub server: ServerConfig,
    pub base_url: String,
    pub route_id: Option<String>,
    pub pool: HttpClientPool,
}

impl EmbyFamilyClient {
    pub fn new(
        kind: ProviderKind,
        server: ServerConfig,
        base_url: String,
        route_id: Option<String>,
        pool: HttpClientPool,
    ) -> Self {
        Self {
            kind,
            server,
            base_url: ServerConfig::normalize_base_url(&base_url),
            route_id,
            pool,
        }
    }

    pub fn client(&self) -> Result<Client, ProviderError> {
        Ok(self.pool.client_for_server(&self.server)?)
    }

    pub fn no_redirect_client(&self) -> Result<Client, ProviderError> {
        Ok(self.pool.no_redirect_client_for_server(&self.server)?)
    }

    /// 区分 Emby（`X-Emby-Authorization`）与 Jellyfin（`Authorization`）的标准认证请求头，动态随 Hills / Beaver 身份切换
    pub fn auth_header_pair(&self, token_override: Option<&str>) -> (&'static str, String) {
        let id = self.pool.request_identity();
        let token = token_override.unwrap_or(&self.server.access_token);
        let device_id = format!("{}-{}", id.device_id_prefix(), self.server.id);
        let client_name = id.client_name();
        let client_version = id.client_version();
        let scheme = match self.kind {
            ProviderKind::Emby => "Emby",
            ProviderKind::Jellyfin | ProviderKind::FnOs => "MediaBrowser",
        };
        let header_value = if token.is_empty() {
            format!(
                "{scheme} Client=\"{client_name}\", Device=\"Windows\", DeviceId=\"{device_id}\", Version=\"{client_version}\""
            )
        } else {
            format!(
                "{scheme} Client=\"{client_name}\", Device=\"Windows\", DeviceId=\"{device_id}\", Version=\"{client_version}\", Token=\"{token}\""
            )
        };
        match self.kind {
            ProviderKind::Emby => ("X-Emby-Authorization", header_value),
            ProviderKind::Jellyfin => ("Authorization", header_value),
            ProviderKind::FnOs => ("Authorization", header_value),
        }
    }

    pub fn media_http_headers(&self) -> Vec<(String, String)> {
        let id = self.pool.request_identity();
        let mut headers = vec![("User-Agent".to_string(), id.user_agent().to_string())];
        if !self.server.access_token.is_empty() {
            match self.kind {
                ProviderKind::Emby => {
                    headers.push(("X-Emby-Token".into(), self.server.access_token.clone()));
                    headers.push(("X-Emby-Authorization".into(), self.auth_header_pair(None).1));
                }
                ProviderKind::Jellyfin => {
                    headers.push((
                        "Authorization".into(),
                        self.auth_header_pair(None).1,
                    ));
                }
                ProviderKind::FnOs => {}
            }
        }
        headers
    }

    pub async fn get_json(&self, path: &str) -> Result<Value, ProviderError> {
        let url = format!("{}{path}", self.base_url);
        let (hk, hv) = self.auth_header_pair(None);
        let resp = self
            .client()?
            .get(&url)
            .header(hk, hv)
            .header("X-Emby-Token", &self.server.access_token)
            .send()
            .await?;
        check_resp(resp).await
    }

    pub async fn post_json(&self, path: &str, body: &Value) -> Result<Value, ProviderError> {
        let url = format!("{}{path}", self.base_url);
        let (hk, hv) = self.auth_header_pair(None);
        let resp = self
            .client()?
            .post(&url)
            .header(hk, hv)
            .header("X-Emby-Token", &self.server.access_token)
            .json(body)
            .send()
            .await?;
        check_resp(resp).await
    }

    pub async fn delete_empty(&self, path: &str) -> Result<(), ProviderError> {
        let url = format!("{}{path}", self.base_url);
        let (hk, hv) = self.auth_header_pair(None);
        let resp = self
            .client()?
            .delete(&url)
            .header(hk, hv)
            .header("X-Emby-Token", &self.server.access_token)
            .send()
            .await?;
        if resp.status().is_success() {
            Ok(())
        } else {
            let status = resp.status().as_u16();
            let message = resp.text().await.unwrap_or_default();
            Err(ProviderError::HttpStatus { status, message })
        }
    }

    pub async fn post_empty(&self, path: &str) -> Result<(), ProviderError> {
        let url = format!("{}{path}", self.base_url);
        let (hk, hv) = self.auth_header_pair(None);
        let resp = self
            .client()?
            .post(&url)
            .header(hk, hv)
            .header("X-Emby-Token", &self.server.access_token)
            .send()
            .await?;
        if resp.status().is_success() {
            Ok(())
        } else {
            let status = resp.status().as_u16();
            let message = resp.text().await.unwrap_or_default();
            Err(ProviderError::HttpStatus { status, message })
        }
    }

    /// 最佳努力获取服务端公开名称（用于用户留空显示名称时自动命名）
    async fn fetch_public_server_name(&self) -> Option<String> {
        let url = format!("{}/System/Info/Public", self.base_url);
        let resp = self.client().ok()?.get(&url).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let val: Value = resp.json().await.ok()?;
        val.get("ServerName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }

    pub async fn authenticate(&self, creds: &ServerCredentials) -> Result<AuthSession, ProviderError> {
        match creds {
            ServerCredentials::Password { username, password } => {
                let url = format!("{}/Users/AuthenticateByName", self.base_url);
                let (hk, hv) = self.auth_header_pair(Some(""));
                let resp = self
                    .client()?
                    .post(&url)
                    .header(hk, hv)
                    .json(&json!({
                        "Username": username,
                        "Pw": password,
                    }))
                    .send()
                    .await?;
                let val = check_resp(resp).await?;
                let access_token = val
                    .get("AccessToken")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ProviderError::Auth("响应缺少 AccessToken".into()))?
                    .to_string();
                let user = val.get("User");
                let user_id = user
                    .and_then(|u| u.get("Id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| ProviderError::Auth("响应缺少 User.Id".into()))?
                    .to_string();
                let resolved_name = user
                    .and_then(|u| u.get("Name"))
                    .and_then(Value::as_str)
                    .unwrap_or(username)
                    .to_string();
                let server_name = self.fetch_public_server_name().await;
                Ok(AuthSession {
                    user_id,
                    username: resolved_name,
                    access_token,
                    server_name,
                })
            }
            ServerCredentials::ApiKey { api_key, user_id } => {
                let url = format!("{}/Users", self.base_url);
                let resp = self
                    .client()?
                    .get(&url)
                    .header("X-Emby-Token", api_key)
                    .send()
                    .await?;
                let val = check_resp(resp).await?;
                let users = val.as_array().cloned().unwrap_or_default();
                let chosen = if let Some(uid) = user_id {
                    users.iter().find(|u| u.get("Id").and_then(Value::as_str) == Some(uid.as_str()))
                } else {
                    users.first()
                };
                let (uid, uname) = match chosen {
                    Some(u) => (
                        u.get("Id").and_then(Value::as_str).unwrap_or_default().to_string(),
                        u.get("Name").and_then(Value::as_str).unwrap_or("API User").to_string(),
                    ),
                    None => (
                        user_id.clone().unwrap_or_default(),
                        "API Key".to_string(),
                    ),
                };
                let server_name = self.fetch_public_server_name().await;
                Ok(AuthSession {
                    user_id: uid,
                    username: uname,
                    access_token: api_key.clone(),
                    server_name,
                })
            }
        }
    }

    pub async fn ping(&self) -> Result<(), ProviderError> {
        let url = format!("{}/System/Ping", self.base_url);
        let resp = self.client()?.get(&url).send().await?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(ProviderError::HttpStatus {
                status: resp.status().as_u16(),
                message: "Ping 失败".into(),
            })
        }
    }

    pub async fn get_libraries(&self) -> Result<Vec<MediaLibrary>, ProviderError> {
        let path = format!("/Users/{}/Views", self.server.user_id);
        let val = self.get_json(&path).await?;
        let parsed: EmbyItemsResponse =
            serde_json::from_value(val).map_err(|e| ProviderError::Parse(e.to_string()))?;

        Ok(parsed
            .items
            .into_iter()
            .map(|dto| {
                let poster_url = dto
                    .image_tags
                    .as_ref()
                    .and_then(|t| t.get("Primary"))
                    .map(|tag| self.primary_image_url(&dto.id, tag, 560));
                MediaLibrary {
                    id: dto.id,
                    server_id: self.server.id.clone(),
                    name: dto.name,
                    collection_type: dto.collection_type.unwrap_or_default(),
                    poster_url,
                }
            })
            .collect())
    }

    pub async fn get_resume_items(&self, limit: usize) -> Result<Vec<MediaItem>, ProviderError> {
        let path = format!(
            "/Users/{}/Items/Resume?Limit={limit}&Recursive=true&Fields=PrimaryImageAspectRatio,Overview,MediaSources,ProviderIds,Genres,OfficialRating,CommunityRating,CriticRating,ProductionYear,PremiereDate&ImageTypeLimit=1&MediaTypes=Video",
            self.server.user_id
        );
        let val = self.get_json(&path).await?;
        let parsed: EmbyItemsResponse =
            serde_json::from_value(val).map_err(|e| ProviderError::Parse(e.to_string()))?;
        Ok(parsed.items.into_iter().map(|d| self.map_item(d)).collect())
    }

    pub async fn get_latest_items(
        &self,
        library_id: &str,
        limit: usize,
    ) -> Result<Vec<MediaItem>, ProviderError> {
        let path = format!(
            "/Users/{}/Items/Latest?ParentId={library_id}&Limit={limit}&Fields=Overview,MediaSources,ProviderIds,PrimaryImageAspectRatio,Genres,OfficialRating,CommunityRating,CriticRating,ProductionYear,PremiereDate&IncludeItemTypes=Movie,Series",
            self.server.user_id
        );
        let val = self.get_json(&path).await?;
        let items: Vec<EmbyItemDto> = if val.is_array() {
            serde_json::from_value(val).map_err(|e| ProviderError::Parse(e.to_string()))?
        } else {
            let parsed: EmbyItemsResponse =
                serde_json::from_value(val).map_err(|e| ProviderError::Parse(e.to_string()))?;
            parsed.items
        };
        Ok(items.into_iter().map(|d| self.map_item(d)).collect())
    }

    pub async fn query_items(&self, query: &ItemQuery) -> Result<PagedResult<MediaItem>, ProviderError> {
        let include_types = match query.media_kind {
            Some(MediaKind::Movie) => "Movie",
            Some(MediaKind::Series) => "Series",
            Some(MediaKind::Episode) => "Episode",
            Some(MediaKind::Video) => "Video,MusicVideo",
            Some(MediaKind::Channel) => "LiveTvChannel,TvChannel,Channel",
            Some(MediaKind::BoxSet) => "BoxSet",
            Some(MediaKind::Person) => "Person",
            None if query.only_favorite => "Movie,Series,Episode,Video,MusicVideo,BoxSet",
            _ => "Movie,Series",
        };
        let mut params = vec![
            ("Recursive", "true".to_string()),
            ("IncludeItemTypes", include_types.to_string()),
            ("Fields", "Overview,MediaSources,ProviderIds,Genres,OfficialRating,CommunityRating,CriticRating,ProductionYear,PremiereDate,DateCreated".to_string()),
            ("StartIndex", query.start_index.to_string()),
            ("Limit", query.limit.to_string()),
            ("SortBy", query.sort_by.emby_field().to_string()),
            (
                "SortOrder",
                if query.sort_desc {
                    "Descending".to_string()
                } else {
                    "Ascending".to_string()
                },
            ),
        ];

        if let Some(lib) = &query.library_id
            && !lib.is_empty()
        {
            params.push(("ParentId", lib.clone()));
        }
        if let Some(term) = &query.search_term
            && !term.trim().is_empty()
        {
            params.push(("SearchTerm", term.trim().to_string()));
        }
        if let Some(genre) = &query.genre
            && !genre.trim().is_empty()
        {
            params.push(("Genres", genre.trim().to_string()));
        }
        if let Some(year) = query.year {
            params.push(("Years", year.to_string()));
        }
        if let Some(pid) = &query.person_id
            && !pid.trim().is_empty()
        {
            params.push(("PersonIds", pid.trim().to_string()));
        }
        let mut filters = Vec::new();
        if query.only_unplayed {
            filters.push("IsUnplayed");
        }
        if query.only_favorite {
            filters.push("IsFavorite");
        }
        if !filters.is_empty() {
            params.push(("Filters", filters.join(",")));
        }

        let query_str = encode_query(&params);
        let path = format!("/Users/{}/Items?{query_str}", self.server.user_id);
        let val = self.get_json(&path).await?;
        let parsed: EmbyItemsResponse =
            serde_json::from_value(val).map_err(|e| ProviderError::Parse(e.to_string()))?;

        Ok(PagedResult {
            items: parsed.items.into_iter().map(|d| self.map_item(d)).collect(),
            total_count: parsed.total_record_count,
        })
    }

    pub async fn search(&self, keyword: &str, limit: usize) -> Result<Vec<MediaItem>, ProviderError> {
        self.search_filtered(keyword, &[MediaKind::Movie, MediaKind::Series], limit)
            .await
    }

    /// 按多类型筛选并发检索影视条目与演职人员
    pub async fn search_filtered(
        &self,
        keyword: &str,
        kinds: &[MediaKind],
        limit: usize,
    ) -> Result<Vec<MediaItem>, ProviderError> {
        let trimmed = keyword.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let effective_kinds = if kinds.is_empty() {
            MediaKind::SEARCH_FILTER_KINDS
        } else {
            kinds
        };
        let want_person = effective_kinds.contains(&MediaKind::Person);
        let mut item_type_tokens: Vec<&str> = Vec::new();
        for &k in effective_kinds {
            match k {
                MediaKind::Movie => item_type_tokens.push("Movie"),
                MediaKind::Series => item_type_tokens.push("Series"),
                MediaKind::Episode => item_type_tokens.push("Episode"),
                MediaKind::Video => item_type_tokens.push("Video,MusicVideo"),
                MediaKind::Channel => item_type_tokens.push("LiveTvChannel,TvChannel,Channel"),
                MediaKind::BoxSet => item_type_tokens.push("BoxSet"),
                _ => {}
            }
        }

        let items_fut = async {
            if item_type_tokens.is_empty() {
                return None;
            }
            let params = vec![
                ("Recursive", "true".to_string()),
                ("IncludeItemTypes", item_type_tokens.join(",")),
                ("SearchTerm", trimmed.to_string()),
                ("Limit", limit.to_string()),
                (
                    "Fields",
                    "Overview,MediaSources,ProviderIds,Genres,OfficialRating,CommunityRating,CriticRating,ProductionYear,PremiereDate,PrimaryImageAspectRatio".to_string(),
                ),
            ];
            let path = format!(
                "/Users/{}/Items?{}",
                self.server.user_id,
                encode_query(&params)
            );
            let res = self.get_json(&path).await.and_then(|val| {
                let parsed: EmbyItemsResponse =
                    serde_json::from_value(val).map_err(|e| ProviderError::Parse(e.to_string()))?;
                let mut list: Vec<MediaItem> =
                    parsed.items.into_iter().map(|d| self.map_item(d)).collect();
                list.retain(|it| effective_kinds.contains(&it.kind));
                Ok(list)
            });
            Some(res)
        };

        let persons_fut = async {
            if !want_person {
                return None;
            }
            let params = vec![
                ("SearchTerm", trimmed.to_string()),
                ("Limit", limit.to_string()),
                ("UserId", self.server.user_id.clone()),
                ("ImageTypeLimit", "1".to_string()),
                ("Fields", "PrimaryImageAspectRatio".to_string()),
            ];
            let path = format!("/Persons?{}", encode_query(&params));
            let res = self.get_json(&path).await.and_then(|val| {
                let parsed: EmbyItemsResponse =
                    serde_json::from_value(val).map_err(|e| ProviderError::Parse(e.to_string()))?;
                let list: Vec<MediaItem> = parsed
                    .items
                    .into_iter()
                    .map(|d| {
                        let mut item = self.map_item(d);
                        // 部分 Emby/Jellyfin 版本的 /Persons 接口不返回 Type 字段，这里强制标记为 Person
                        item.kind = MediaKind::Person;
                        item
                    })
                    .collect();
                Ok(list)
            });
            Some(res)
        };

        let (items_opt, persons_opt) = tokio::join!(items_fut, persons_fut);
        let mut combined: Vec<MediaItem> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut any_ok = false;
        let mut last_err: Option<ProviderError> = None;

        for opt in [items_opt, persons_opt] {
            match opt {
                Some(Ok(list)) => {
                    any_ok = true;
                    for it in list {
                        if seen.insert((it.kind, it.id.clone())) {
                            combined.push(it);
                        }
                    }
                }
                Some(Err(e)) => {
                    last_err = Some(e);
                }
                None => {}
            }
        }

        if any_ok {
            Ok(combined)
        } else if let Some(err) = last_err {
            Err(err)
        } else {
            Ok(Vec::new())
        }
    }

    pub async fn get_item_detail(&self, item_id: &str) -> Result<MediaDetail, ProviderError> {
        let path = format!(
            "/Users/{}/Items/{item_id}?Fields=Overview,Genres,Studios,People,MediaSources,MediaStreams,Chapters,ProviderIds,Taglines,OfficialRating,CommunityRating,CriticRating,ProductionYear,PremiereDate,ExternalUrls,DateCreated",
            self.server.user_id
        );
        let val = self.get_json(&path).await?;
        let dto: EmbyItemDto =
            serde_json::from_value(val).map_err(|e| ProviderError::Parse(e.to_string()))?;

        // 保留构建相册与外部链接所需的原始标签和外链列表
        let raw_date_created = dto.date_created.clone();
        let raw_external_urls = dto.external_urls.clone();
        let raw_backdrop_tags = dto.backdrop_image_tags.clone().unwrap_or_default();
        let raw_parent_backdrop_id = dto.parent_backdrop_item_id.clone();
        let raw_parent_backdrop_tags = dto.parent_backdrop_image_tags.clone().unwrap_or_default();
        let raw_image_tags = dto.image_tags.clone().unwrap_or_default();
        let raw_series_id = dto.series_id.clone();
        let raw_series_primary_tag = dto.series_primary_image_tag.clone();

        let item = self.map_item(dto.clone());
        let tagline = dto.tagline.or_else(|| dto.taglines.into_iter().next());
        let studios = dto.studios.into_iter().map(|s| s.name).collect();
        let people = dto
            .people
            .into_iter()
            .take(18)
            .map(|p| {
                let tag = p
                    .primary_image_tag
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        p.image_tags
                            .as_ref()
                            .and_then(|m| m.get("Primary"))
                            .map(String::as_str)
                            .filter(|s| !s.is_empty())
                    });
                let avatar_url = match (p.id.as_deref().filter(|s| !s.is_empty()), tag) {
                    (Some(pid), Some(t)) => Some(self.primary_image_url(pid, t, 240)),
                    _ => None,
                };
                let person_id = p.id.filter(|s| !s.is_empty());
                PersonInfo {
                    id: person_id,
                    name: p.name,
                    role: p.role,
                    kind: p.kind,
                    avatar_url,
                }
            })
            .collect();
        let chapters = dto
            .chapters
            .into_iter()
            .enumerate()
            .map(|(idx, c)| {
                let name = if c.name.trim().is_empty() {
                    format!("Chapter {:02}", idx + 1)
                } else {
                    c.name
                };
                let image_url = c
                    .image_tag
                    .as_deref()
                    .filter(|t| !t.trim().is_empty())
                    .map(|tag| {
                        format!(
                            "{}/Items/{item_id}/Images/Chapter/{idx}?maxWidth=480&quality=90&tag={tag}&api_key={}",
                            self.base_url, self.server.access_token
                        )
                    });
                ChapterInfo {
                    name,
                    start_sec: c.start_position_ticks.unwrap_or(0) as f64 / TICKS_PER_SEC,
                    image_url,
                }
            })
            .collect();

        // 构建去重相册（横版背景/剧照 + 竖版海报）
        let mut gallery_images: Vec<GalleryImageInfo> = Vec::new();
        let mut seen_urls = std::collections::HashSet::new();
        let mut push_gallery = |url: String, is_landscape: bool, label: &str| {
            if seen_urls.insert(url.clone()) {
                gallery_images.push(GalleryImageInfo {
                    url,
                    is_landscape,
                    label: label.to_string(),
                });
            }
        };
        if !raw_backdrop_tags.is_empty() {
            for (idx, tag) in raw_backdrop_tags.iter().enumerate() {
                let url = format!(
                    "{}/Items/{item_id}/Images/Backdrop/{idx}?maxWidth=1280&quality=88&tag={tag}&api_key={}",
                    self.base_url, self.server.access_token
                );
                push_gallery(url, true, "剧照");
            }
        } else if let Some(pid) = raw_parent_backdrop_id
            .as_deref()
            .or(raw_series_id.as_deref())
        {
            for (idx, tag) in raw_parent_backdrop_tags.iter().enumerate() {
                let url = format!(
                    "{}/Items/{pid}/Images/Backdrop/{idx}?maxWidth=1280&quality=88&tag={tag}&api_key={}",
                    self.base_url, self.server.access_token
                );
                push_gallery(url, true, "背景");
            }
        }
        if let Some(thumb_tag) = raw_image_tags.get("Thumb").filter(|s| !s.is_empty()) {
            push_gallery(self.thumb_image_url(item_id, thumb_tag, 960), true, "缩略图");
        }
        if let Some(primary_tag) = raw_image_tags.get("Primary").filter(|s| !s.is_empty()) {
            let is_landscape = item.kind == MediaKind::Episode;
            push_gallery(
                self.primary_image_url(item_id, primary_tag, 720),
                is_landscape,
                if is_landscape { "剧照" } else { "海报" },
            );
        }
        if item.kind == MediaKind::Episode
            && let (Some(sid), Some(stag)) = (
                raw_series_id.as_deref(),
                raw_series_primary_tag.as_deref().filter(|s| !s.is_empty()),
            )
        {
            push_gallery(self.primary_image_url(sid, stag, 720), false, "海报");
        }

        // 构建外部链接（优先服务端 ExternalUrls，按名称去重后补全 IMDb / TheMovieDb / Trakt）
        let mut external_links: Vec<ExternalLinkInfo> = Vec::new();
        let mut seen_links = std::collections::HashSet::new();
        for ext in raw_external_urls {
            let name = ext.name.trim().to_string();
            let url = ext.url.trim().to_string();
            if !name.is_empty()
                && !url.is_empty()
                && seen_links.insert(name.to_ascii_lowercase())
            {
                external_links.push(ExternalLinkInfo { name, url });
            }
        }
        let is_tv = matches!(item.kind, MediaKind::Series | MediaKind::Episode);
        if let Some(imdb) = item.imdb_id.as_deref().filter(|s| !s.trim().is_empty()) {
            if seen_links.insert("imdb".to_string()) {
                external_links.push(ExternalLinkInfo {
                    name: "IMDb".to_string(),
                    url: format!("https://www.imdb.com/title/{}", imdb.trim()),
                });
            }
        }
        if let Some(tmdb) = item.tmdb_id.as_deref().filter(|s| !s.trim().is_empty()) {
            if seen_links.insert("themoviedb".to_string()) {
                let kind_seg = if is_tv { "tv" } else { "movie" };
                external_links.push(ExternalLinkInfo {
                    name: "TheMovieDb".to_string(),
                    url: format!("https://www.themoviedb.org/{kind_seg}/{}", tmdb.trim()),
                });
            }
        }
        if !seen_links.contains("trakt") {
            let trakt_url = if let Some(imdb) =
                item.imdb_id.as_deref().filter(|s| !s.trim().is_empty())
            {
                Some(format!("https://trakt.tv/search/imdb/{}", imdb.trim()))
            } else {
                item.tmdb_id
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|tmdb| {
                        let id_type = if is_tv { "show" } else { "movie" };
                        format!(
                            "https://trakt.tv/search/tmdb/{}?id_type={id_type}",
                            tmdb.trim()
                        )
                    })
            };
            if let Some(url) = trakt_url {
                external_links.push(ExternalLinkInfo {
                    name: "Trakt".to_string(),
                    url,
                });
            }
        }

        // 格式化添加时间（ISO8601 前 19 位 `YYYY-MM-DD HH:MM:SS`）
        let date_created = raw_date_created.as_deref().and_then(|s| {
            let trimmed = s.trim();
            if trimmed.len() >= 19 {
                Some(trimmed[..19].replace('T', " "))
            } else if !trimmed.is_empty() {
                Some(trimmed.to_string())
            } else {
                None
            }
        });

        let media_sources = dto
            .media_sources
            .into_iter()
            .map(map_media_source)
            .collect();

        Ok(MediaDetail {
            item,
            tagline,
            genres: dto.genres,
            studios,
            people,
            media_sources,
            chapters,
            date_created,
            gallery_images,
            external_links,
        })
    }

    pub async fn get_seasons_and_episodes(&self, series_id: &str) -> Result<SeriesTree, ProviderError> {
        let seasons_path = format!(
            "/Shows/{series_id}/Seasons?UserId={}&Fields=ItemCounts",
            self.server.user_id
        );
        let seasons_val = self.get_json(&seasons_path).await?;
        let seasons_resp: EmbyItemsResponse =
            serde_json::from_value(seasons_val).map_err(|e| ProviderError::Parse(e.to_string()))?;

        let episodes_path = format!(
            "/Shows/{series_id}/Episodes?UserId={}&Fields=Overview,MediaSources,ProviderIds,OfficialRating,CommunityRating,CriticRating,ProductionYear,PremiereDate",
            self.server.user_id
        );
        let ep_val = self.get_json(&episodes_path).await?;
        let ep_resp: EmbyItemsResponse =
            serde_json::from_value(ep_val).map_err(|e| ProviderError::Parse(e.to_string()))?;

        let seasons: Vec<SeasonInfo> = seasons_resp
            .items
            .into_iter()
            .map(|s| SeasonInfo {
                id: s.id,
                name: s.name,
                season_number: s.index_number.unwrap_or(1),
                episode_count: s.child_count.unwrap_or(0),
            })
            .collect();

        let mut grouped: std::collections::BTreeMap<i32, Vec<MediaItem>> =
            std::collections::BTreeMap::new();
        for ep in ep_resp.items {
            let snum = ep.parent_index_number.unwrap_or(1);
            grouped.entry(snum).or_default().push(self.map_item(ep));
        }

        Ok(SeriesTree {
            seasons,
            episodes_by_season: grouped.into_iter().collect(),
        })
    }

    pub async fn resolve_playback(
        &self,
        item_id: &str,
        media_source_id: Option<&str>,
    ) -> Result<PlaybackInfo, ProviderError> {
        self.resolve_playback_with_options(
            item_id,
            media_source_id,
            &PlaybackResolveOptions::default(),
        )
        .await
    }

    pub async fn resolve_playback_with_options(
        &self,
        item_id: &str,
        media_source_id: Option<&str>,
        opts: &PlaybackResolveOptions,
    ) -> Result<PlaybackInfo, ProviderError> {
        let transcode_bps = opts.quality.max_bitrate();
        let path = if let Some(bps) = transcode_bps {
            format!(
                "/Items/{item_id}/PlaybackInfo?UserId={}&IsPlayback=true&AutoOpenLiveStream=true&MaxStreamingBitrate={bps}&EnableDirectPlay=false&EnableDirectStream=true&EnableTranscoding=true",
                self.server.user_id
            )
        } else {
            format!(
                "/Items/{item_id}/PlaybackInfo?UserId={}&IsPlayback=true&AutoOpenLiveStream=true",
                self.server.user_id
            )
        };
        let id = self.pool.request_identity();
        let body = if let Some(bps) = transcode_bps {
            let conditions = if let Some(max_h) = opts.quality.max_height() {
                json!([{
                    "Condition": "LessThanEqual",
                    "Property": "Height",
                    "Value": max_h.to_string(),
                    "IsRequired": false
                }])
            } else {
                json!([])
            };
            json!({
                "UserId": self.server.user_id,
                "AutoOpenLiveStream": true,
                "IsPlayback": true,
                "MediaSourceId": media_source_id,
                "MaxStreamingBitrate": bps,
                "EnableDirectPlay": false,
                "EnableDirectStream": true,
                "EnableTranscoding": true,
                "DeviceProfile": {
                    "Name": id.client_name(),
                    "MaxStaticBitrate": bps,
                    "MaxStreamingBitrate": bps,
                    "DirectPlayProfiles": [],
                    "TranscodingProfiles": [{
                        "Container": "ts",
                        "Type": "Video",
                        "VideoCodec": "h264,hevc",
                        "AudioCodec": "aac,mp3,ac3,eac3",
                        "Protocol": "hls",
                        "Context": "Streaming",
                        "MaxAudioChannels": "6",
                        "MinSegments": 1,
                        "BreakOnNonKeyFrames": true,
                        "Conditions": conditions
                    }],
                    "SubtitleProfiles": [
                        { "Format": "ass", "Method": "External" },
                        { "Format": "ssa", "Method": "External" },
                        { "Format": "srt", "Method": "External" },
                        { "Format": "subrip", "Method": "External" },
                        { "Format": "vtt", "Method": "External" }
                    ]
                }
            })
        } else {
            json!({
                "UserId": self.server.user_id,
                "AutoOpenLiveStream": true,
                "IsPlayback": true,
                "MediaSourceId": media_source_id,
                "DeviceProfile": {
                    "Name": id.client_name(),
                    "MaxStaticBitrate": 1_000_000_000u64,
                    "MaxStreamingBitrate": 1_000_000_000u64,
                    "DirectPlayProfiles": [
                        { "Type": "Video" }
                    ]
                }
            })
        };
        let val = self.post_json(&path, &body).await?;
        let resp: EmbyPlaybackInfoResponse =
            serde_json::from_value(val).map_err(|e| ProviderError::Parse(e.to_string()))?;

        let source = if let Some(ms_id) = media_source_id {
            resp.media_sources
                .iter()
                .find(|s| s.id == ms_id)
                .or_else(|| resp.media_sources.first())
        } else {
            resp.media_sources.first()
        }
        .ok_or_else(|| ProviderError::Parse("PlaybackInfo 未返回任何 MediaSource".into()))?;

        let base_headers = self.media_http_headers();

        // 提取外挂字幕
        let external_subtitles: Vec<ExternalSubtitleTrack> = source
            .media_streams
            .iter()
            .filter(|s| s.kind.eq_ignore_ascii_case("subtitle") && s.is_external)
            .filter_map(|s| {
                let sub_url = if let Some(du) = &s.delivery_url
                    && !du.is_empty()
                {
                    join_server_relative_url(&self.base_url, du)
                } else {
                    let codec = if s.codec.is_empty() { "srt" } else { &s.codec };
                    format!(
                        "{}/Videos/{item_id}/{}/Subtitles/{}/Stream.{codec}?api_key={}",
                        self.base_url, source.id, s.index, self.server.access_token
                    )
                };
                Some(ExternalSubtitleTrack {
                    title: s
                        .display_title
                        .clone()
                        .or_else(|| s.title.clone())
                        .unwrap_or_else(|| format!("字幕 #{}", s.index)),
                    language: s.language.clone(),
                    codec: s.codec.clone(),
                    url: sub_url,
                    http_headers: base_headers.clone(),
                })
            })
            .collect();

        // 1. 服务端转码 HLS 分支（若服务端返回 TranscodingUrl，直接下发给 libmpv 播放，不做 HEAD/Range 探测）
        if transcode_bps.is_some()
            && let Some(turl) = source
                .transcoding_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            let mut full_url = join_server_relative_url(&self.base_url, turl);
            let lower = full_url.to_ascii_lowercase();
            if !lower.contains("api_key=")
                && !lower.contains("apikey=")
                && !self.server.access_token.is_empty()
            {
                let sep = if full_url.contains('?') { '&' } else { '?' };
                full_url.push_str(&format!("{sep}api_key={}", self.server.access_token));
            }
            return Ok(PlaybackInfo {
                media_url: full_url,
                http_headers: base_headers,
                is_strm_redirect: false,
                is_transcoding: true,
                active_quality: opts.quality,
                external_subtitles,
                start_position_sec: 0.0,
                route_id: self.route_id.clone(),
                media_source_id: Some(source.id.clone()),
            });
        }

        // 2. 原画直连 / STRM 策略（若服务端禁用转码，也优雅回退至这里）
        let remote_strm_url = source.path.as_deref().filter(|p| {
            is_public_http_url(p)
                && (source.is_remote
                    || source
                        .protocol
                        .as_deref()
                        .is_some_and(|pr| pr.eq_ignore_ascii_case("Http")))
        });

        let raw_url = if opts.strm_direct_play
            && let Some(p) = remote_strm_url
        {
            p.to_string()
        } else if let Some(direct) = &source.direct_stream_url
            && !direct.is_empty()
        {
            join_server_relative_url(&self.base_url, direct)
        } else {
            let ext = if source.container.is_empty() {
                "mkv"
            } else {
                source.container.as_str()
            };
            let psid_part = resp
                .play_session_id
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|s| format!("&PlaySessionId={s}"))
                .unwrap_or_default();
            format!(
                "{}/Videos/{item_id}/stream.{ext}?Static=true&MediaSourceId={}{psid_part}&api_key={}",
                self.base_url, source.id, self.server.access_token
            )
        };

        let no_redirect = self.no_redirect_client()?;
        let resolved = StrmResolver::resolve_stream_url_with_policy(
            &no_redirect,
            &raw_url,
            &base_headers,
            opts.strip_cross_origin_token,
        )
        .await
        .unwrap_or(beaver_net::ResolvedStream {
            final_url: raw_url,
            http_headers: base_headers.clone(),
            redirected: false,
            cross_origin: false,
        });

        Ok(PlaybackInfo {
            media_url: resolved.final_url,
            http_headers: resolved.http_headers,
            is_strm_redirect: resolved.redirected || (opts.strm_direct_play && remote_strm_url.is_some()),
            is_transcoding: false,
            active_quality: PlaybackQuality::Original,
            external_subtitles,
            start_position_sec: 0.0,
            route_id: self.route_id.clone(),
            media_source_id: Some(source.id.clone()),
        })
    }

    pub async fn report_progress(&self, report: &ProgressReport) -> Result<(), ProviderError> {
        let endpoint = if report.is_stopped {
            "/Sessions/Playing/Stopped"
        } else {
            "/Sessions/Playing/Progress"
        };
        let ticks = (report.position_sec.max(0.0) * TICKS_PER_SEC) as i64;
        let body = json!({
            "ItemId": report.item_id,
            "MediaSourceId": report.media_source_id,
            "PositionTicks": ticks,
            "IsPaused": report.paused,
            "PlayMethod": "DirectPlay",
        });
        let _ = self.post_json(endpoint, &body).await;
        Ok(())
    }

    pub async fn toggle_played(&self, item_id: &str, played: bool) -> Result<(), ProviderError> {
        let path = format!("/Users/{}/PlayedItems/{item_id}", self.server.user_id);
        if played {
            self.post_empty(&path).await
        } else {
            self.delete_empty(&path).await
        }
    }

    pub async fn toggle_favorite(&self, item_id: &str, favorite: bool) -> Result<(), ProviderError> {
        let path = format!("/Users/{}/FavoriteItems/{item_id}", self.server.user_id);
        if favorite {
            self.post_empty(&path).await
        } else {
            self.delete_empty(&path).await
        }
    }

    /// 检索 Emby / Jellyfin 服务端远程字幕
    pub async fn search_remote_subtitles(
        &self,
        item_id: &str,
        lang: &str,
    ) -> Result<Vec<OnlineSubtitleItem>, ProviderError> {
        let language = if lang.trim().is_empty() { "chi" } else { lang.trim() };
        let path = format!("/Items/{item_id}/RemoteSearch/Subtitles/{language}");
        let val = self.get_json(&path).await?;
        let Some(arr) = val.as_array() else {
            return Ok(Vec::new());
        };
        let mut out = Vec::with_capacity(arr.len());
        for entry in arr {
            let Some(id) = entry.get("Id").and_then(Value::as_str) else {
                continue;
            };
            let title = entry
                .get("Name")
                .and_then(Value::as_str)
                .unwrap_or("远程字幕")
                .to_string();
            let format = entry
                .get("Format")
                .and_then(Value::as_str)
                .unwrap_or("srt")
                .to_lowercase();
            let source = entry
                .get("ProviderName")
                .and_then(Value::as_str)
                .unwrap_or(self.kind.display_name())
                .to_string();
            let lang_code = entry
                .get("ThreeLetterISOLanguageName")
                .and_then(Value::as_str)
                .unwrap_or(language)
                .to_string();
            let downloads = entry.get("DownloadCount").and_then(Value::as_u64);
            out.push(OnlineSubtitleItem {
                id: id.to_string(),
                title,
                lang: lang_code,
                format,
                source,
                download_url: None,
                downloads,
            });
        }
        Ok(out)
    }

    /// 通知服务端下载指定远程字幕并尝试提取新挂载的外挂字幕直链
    pub async fn download_remote_subtitle(
        &self,
        item_id: &str,
        subtitle_id: &str,
    ) -> Result<Option<ExternalSubtitleTrack>, ProviderError> {
        let encoded_sub = subtitle_id
            .replace('%', "%25")
            .replace('/', "%2F")
            .replace(' ', "%20");
        let path = format!("/Items/{item_id}/RemoteSearch/Subtitles/{encoded_sub}");
        self.post_empty(&path).await?;
        let info = self.resolve_playback(item_id, None).await?;
        Ok(info.external_subtitles.into_iter().last())
    }

    /// 解析 Jellyfin 原生 Trickplay 进度条雪碧图元数据
    pub async fn get_trickplay_info(
        &self,
        item_id: &str,
    ) -> Result<Option<TrickplayInfo>, ProviderError> {
        let path = format!("/Users/{}/Items/{item_id}?Fields=Trickplay", self.server.user_id);
        let val = self.get_json(&path).await?;
        let Some(tp_root) = val.get("Trickplay").and_then(Value::as_object) else {
            return Ok(None);
        };
        let Some((_media_source_id, resolutions)) = tp_root.iter().next() else {
            return Ok(None);
        };
        let Some(res_map) = resolutions.as_object() else {
            return Ok(None);
        };
        // 优先挑选分辨率最接近 320px 宽的雪碧图
        let best = res_map
            .iter()
            .filter_map(|(k, v)| k.parse::<u32>().ok().map(|w| (w, v)))
            .min_by_key(|(w, _)| (*w as i64 - 320).abs());
        let Some((width, meta)) = best else {
            return Ok(None);
        };
        let height = meta.get("Height").and_then(Value::as_u64).unwrap_or(180) as u32;
        let tile_width = meta.get("TileWidth").and_then(Value::as_u64).unwrap_or(10) as u32;
        let tile_height = meta.get("TileHeight").and_then(Value::as_u64).unwrap_or(10) as u32;
        let interval_ms = meta
            .get("Interval")
            .and_then(Value::as_u64)
            .unwrap_or(10_000) as u32;
        let thumbnail_count = meta
            .get("ThumbnailCount")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;
        let template = format!(
            "{}/Videos/{item_id}/Trickplay/{width}/{{index}}.jpg",
            self.base_url
        );
        Ok(Some(TrickplayInfo {
            width,
            height,
            tile_width,
            tile_height,
            interval_ms,
            thumbnail_count,
            tile_url_template: template,
        }))
    }

    /// 扫描媒体库（`None` 表示全局扫描全部库）
    pub async fn refresh_library(&self, library_id: Option<&str>) -> Result<(), ProviderError> {
        let path = match library_id {
            Some(id) => format!(
                "/Items/{id}/Refresh?Recursive=true&MetadataRefreshMode=Default"
            ),
            None => "/Library/Refresh".to_string(),
        };
        self.post_empty(&path).await
    }

    /// 刷新指定条目的元数据与图片
    pub async fn refresh_item_metadata(
        &self,
        item_id: &str,
        replace_all: bool,
    ) -> Result<(), ProviderError> {
        let path = format!(
            "/Items/{item_id}/Refresh?MetadataRefreshMode=FullRefresh&ImageRefreshMode=FullRefresh&ReplaceAllMetadata={replace_all}"
        );
        self.post_empty(&path).await
    }

    /// 编辑条目标题或剧情简介（先拉取完整 JSON 再覆盖回写）
    pub async fn update_item_overview(
        &self,
        item_id: &str,
        title: Option<&str>,
        overview: Option<&str>,
    ) -> Result<(), ProviderError> {
        let get_path = format!("/Users/{}/Items/{item_id}", self.server.user_id);
        let mut val = self.get_json(&get_path).await?;
        if let Some(obj) = val.as_object_mut() {
            if let Some(t) = title {
                obj.insert("Name".into(), Value::String(t.to_string()));
            }
            if let Some(o) = overview {
                obj.insert("Overview".into(), Value::String(o.to_string()));
            }
        }
        let post_path = format!("/Items/{item_id}");
        let _ = self.post_json(&post_path, &val).await?;
        Ok(())
    }

    /// 删除指定条目的外挂字幕轨
    pub async fn delete_subtitle(
        &self,
        item_id: &str,
        stream_index: i32,
    ) -> Result<(), ProviderError> {
        let path = format!("/Videos/{item_id}/Subtitles/{stream_index}");
        self.delete_empty(&path).await
    }

    fn primary_image_url(&self, item_id: &str, tag: &str, max_width: u32) -> String {
        format!(
            "{}/Items/{item_id}/Images/Primary?maxWidth={max_width}&quality=85&tag={tag}&api_key={}",
            self.base_url, self.server.access_token
        )
    }

    fn backdrop_image_url(&self, item_id: &str, tag: &str, max_width: u32) -> String {
        format!(
            "{}/Items/{item_id}/Images/Backdrop/0?maxWidth={max_width}&quality=85&tag={tag}&api_key={}",
            self.base_url, self.server.access_token
        )
    }

    fn thumb_image_url(&self, item_id: &str, tag: &str, max_width: u32) -> String {
        format!(
            "{}/Items/{item_id}/Images/Thumb?maxWidth={max_width}&quality=85&tag={tag}&api_key={}",
            self.base_url, self.server.access_token
        )
    }

    fn logo_image_url(&self, item_id: &str, tag: &str, max_width: u32) -> String {
        format!(
            "{}/Items/{item_id}/Images/Logo?maxWidth={max_width}&quality=90&tag={tag}&api_key={}",
            self.base_url, self.server.access_token
        )
    }

    fn map_item(&self, dto: EmbyItemDto) -> MediaItem {
        let kind = match dto.item_type.as_str() {
            "Movie" => MediaKind::Movie,
            "Series" => MediaKind::Series,
            "Season" => MediaKind::Season,
            "Episode" => MediaKind::Episode,
            "Video" | "MusicVideo" => MediaKind::Video,
            "LiveTvChannel" | "TvChannel" | "Channel" => MediaKind::Channel,
            "BoxSet" => MediaKind::BoxSet,
            "Person" => MediaKind::Person,
            _ => MediaKind::Unknown,
        };
        let own_primary_tag = dto
            .image_tags
            .as_ref()
            .and_then(|t| t.get("Primary"))
            .map(String::as_str)
            .filter(|s| !s.is_empty());
        let own_thumb_tag = dto
            .image_tags
            .as_ref()
            .and_then(|t| t.get("Thumb"))
            .map(String::as_str)
            .filter(|s| !s.is_empty());
        let own_backdrop_tag = dto
            .backdrop_image_tags
            .as_ref()
            .and_then(|tags| tags.first())
            .map(String::as_str)
            .filter(|s| !s.is_empty());

        let is_episode = kind == MediaKind::Episode;
        let poster_url = own_primary_tag
            .map(|tag| {
                // 控制尺寸在 GPUI D3D11 512px 共享纹理图集阈值内，实现海报/剧照合批渲染并减少独立 CreateTexture2D 开销
                let width = if is_episode { 512 } else { 320 };
                self.primary_image_url(&dto.id, tag, width)
            })
            .or_else(|| {
                let sid = dto.series_id.as_deref()?;
                let tag = dto.series_primary_image_tag.as_deref().filter(|s| !s.is_empty())?;
                Some(self.primary_image_url(sid, tag, 320))
            });
        // 单集专属 16:9 剧照仅从本集自身图像标签提取，绝不继承整剧竖版海报或共享背景
        let still_url = if is_episode {
            own_primary_tag
                .map(|tag| self.primary_image_url(&dto.id, tag, 512))
                .or_else(|| own_thumb_tag.map(|tag| self.thumb_image_url(&dto.id, tag, 512)))
                .or_else(|| own_backdrop_tag.map(|tag| self.backdrop_image_url(&dto.id, tag, 960)))
        } else {
            None
        };
        let backdrop_url = own_backdrop_tag
            .map(|tag| self.backdrop_image_url(&dto.id, tag, 1280))
            .or_else(|| {
                let p_id = dto.parent_backdrop_item_id.as_deref().or(dto.series_id.as_deref())?;
                let p_tag = dto
                    .parent_backdrop_image_tags
                    .as_ref()?
                    .first()
                    .map(String::as_str)
                    .filter(|s| !s.is_empty())?;
                Some(self.backdrop_image_url(p_id, p_tag, 1280))
            })
            .or_else(|| {
                let t_id = dto.parent_thumb_item_id.as_deref().or(dto.series_id.as_deref())?;
                let t_tag = dto.parent_thumb_image_tag.as_deref().filter(|s| !s.is_empty())?;
                Some(self.thumb_image_url(t_id, t_tag, 960))
            });
        let logo_url = dto
            .image_tags
            .as_ref()
            .and_then(|t| t.get("Logo"))
            .map(|tag| self.logo_image_url(&dto.id, tag, 500))
            .or_else(|| {
                let p_id = dto.parent_logo_item_id.as_deref().or(dto.series_id.as_deref())?;
                let p_tag = dto.parent_logo_image_tag.as_deref()?;
                Some(self.logo_image_url(p_id, p_tag, 500))
            });
        let resolution_tag = dto
            .media_sources
            .first()
            .and_then(extract_resolution_tag);

        let user_data = dto.user_data.unwrap_or_default();
        let tmdb_id = dto
            .provider_ids
            .as_ref()
            .and_then(|m| m.get("Tmdb").or_else(|| m.get("tmdb")))
            .cloned();
        let imdb_id = dto
            .provider_ids
            .as_ref()
            .and_then(|m| m.get("Imdb").or_else(|| m.get("imdb")))
            .cloned();

        let year = dto.production_year.or_else(|| {
            dto.premiere_date
                .as_deref()
                .and_then(|s| s.get(..4))
                .and_then(|y| y.parse::<i32>().ok())
        });
        let community_rating = dto.community_rating.filter(|&r| r > 0.0).or_else(|| {
            dto.critic_rating
                .filter(|&r| r > 0.0)
                .map(|r| if r > 10.0 { r / 10.0 } else { r })
        });

        MediaItem {
            id: dto.id,
            server_id: self.server.id.clone(),
            server_name: self.server.name.clone(),
            provider_kind: self.kind,
            title: dto.name,
            original_title: dto.original_title,
            kind,
            year,
            community_rating,
            overview: dto.overview.unwrap_or_default(),
            poster_url,
            backdrop_url,
            still_url,
            logo_url,
            official_rating: dto.official_rating,
            genres: dto.genres,
            tmdb_id,
            imdb_id,
            position_sec: user_data.playback_position_ticks.unwrap_or(0) as f64 / TICKS_PER_SEC,
            duration_sec: dto.run_time_ticks.unwrap_or(0) as f64 / TICKS_PER_SEC,
            played: user_data.played.unwrap_or(false),
            favorite: user_data.is_favorite.unwrap_or(false),
            resolution_tag,
            series_id: dto.series_id,
            series_name: dto.series_name,
            season_number: dto.parent_index_number,
            episode_number: dto.index_number,
            date_created: dto.date_created,
            premiere_date: dto.premiere_date,
            last_played_at: user_data.last_played_date,
            extra_sources: Vec::new(),
        }
    }
}

fn map_media_source(src: EmbyMediaSourceDto) -> MediaSourceInfo {
    let is_remote_strm = src.is_remote
        || src
            .protocol
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case("Http"))
        || src
            .path
            .as_deref()
            .is_some_and(|p| p.to_ascii_lowercase().ends_with(".strm"));
    MediaSourceInfo {
        id: src.id,
        name: src.name,
        container: src.container,
        size_bytes: src.size,
        bitrate: src.bitrate,
        is_remote_strm,
        direct_stream_url: src.direct_stream_url,
        streams: src
            .media_streams
            .into_iter()
            .map(|s| {
                let video_range = s
                    .video_range_type
                    .filter(|v| !v.trim().is_empty())
                    .or_else(|| s.video_range.filter(|v| !v.trim().is_empty()));
                let frame_rate = s.average_frame_rate.or(s.real_frame_rate);
                MediaStreamInfo {
                    index: s.index,
                    kind: s.kind,
                    codec: s.codec,
                    language: s.language,
                    display_language: s.display_language,
                    title: s.title,
                    display_title: s.display_title.unwrap_or_default(),
                    is_external: s.is_external,
                    is_default: s.is_default,
                    bitrate: s.bit_rate,
                    video_range,
                    bit_depth: s.bit_depth,
                    pixel_format: s.pixel_format,
                    width: s.width,
                    height: s.height,
                    aspect_ratio: s.aspect_ratio,
                    frame_rate,
                    channels: s.channels,
                    sample_rate: s.sample_rate,
                }
            })
            .collect(),
    }
}

fn extract_resolution_tag(src: &EmbyMediaSourceDto) -> Option<String> {
    let video = src
        .media_streams
        .iter()
        .find(|s| s.kind.eq_ignore_ascii_case("video"))?;
    let width = video.width.unwrap_or(0);
    let res = if width >= 3600 {
        "4K"
    } else if width >= 1800 {
        "1080P"
    } else if width >= 1200 {
        "720P"
    } else {
        ""
    };
    let range = video
        .video_range_type
        .as_deref()
        .or(video.video_range.as_deref())
        .unwrap_or("")
        .to_ascii_lowercase();
    let hdr = if range.contains("dovi") || range.contains("dolby") {
        "DV"
    } else if range.contains("hdr") {
        "HDR"
    } else {
        ""
    };
    match (res, hdr) {
        ("", "") => None,
        (r, "") => Some(r.to_string()),
        ("", h) => Some(h.to_string()),
        (r, h) => Some(format!("{r} {h}")),
    }
}

fn ensure_leading_slash(path: &str) -> String {
    if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    }
}

/// 仅接受非回环的 HTTP/HTTPS 直链，防止误用 Emby 服务端内部 STRM 代理地址（如 `127.0.0.1:8080`）
fn is_public_http_url(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let lower = host.trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
    lower != "localhost" && lower != "127.0.0.1" && lower != "::1" && lower != "0.0.0.0"
}

fn encode_query(params: &[(&str, String)]) -> String {
    params
        .iter()
        .map(|(k, v)| {
            let encoded = v
                .replace('%', "%25")
                .replace(' ', "%20")
                .replace('&', "%26")
                .replace('+', "%2B")
                .replace('#', "%23");
            format!("{k}={encoded}")
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// 将服务端返回的相对路径安全拼接到 `base_url`（避免反向代理子路径如 `/emby/emby/...` 重复叠加）
fn join_server_relative_url(base_url: &str, rel_path: &str) -> String {
    if rel_path.starts_with("http://") || rel_path.starts_with("https://") {
        return rel_path.to_string();
    }
    let normalized_base = ServerConfig::normalize_base_url(base_url);
    let rel = ensure_leading_slash(rel_path);
    if let Ok(parsed) = url::Url::parse(&normalized_base) {
        let base_path = parsed.path().trim_end_matches('/');
        if !base_path.is_empty()
            && (rel == base_path || rel.starts_with(&format!("{base_path}/")))
            && let Some(stripped) = normalized_base.strip_suffix(base_path)
        {
            return format!("{stripped}{rel}");
        }
    }
    format!("{normalized_base}{rel}")
}

async fn check_resp(resp: reqwest::Response) -> Result<Value, ProviderError> {
    let status = resp.status();
    if !status.is_success() {
        let message = resp.text().await.unwrap_or_default();
        return Err(ProviderError::HttpStatus {
            status: status.as_u16(),
            message,
        });
    }
    let text = resp.text().await.unwrap_or_default();
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&text).map_err(|e| ProviderError::Parse(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::join_server_relative_url;

    #[test]
    fn join_server_relative_url_dedups_subpath() {
        // 无子路径
        assert_eq!(
            join_server_relative_url("https://emby.hills.com", "/Videos/1/stream.mkv"),
            "https://emby.hills.com/Videos/1/stream.mkv"
        );
        // 有子路径且服务端未带前缀
        assert_eq!(
            join_server_relative_url("https://emby.hills.com:8920/emby", "/Videos/1/stream.mkv"),
            "https://emby.hills.com:8920/emby/Videos/1/stream.mkv"
        );
        // 有子路径且服务端已带前缀（去重避免 /emby/emby/）
        assert_eq!(
            join_server_relative_url(
                "https://emby.hills.com:8920/emby",
                "/emby/Videos/1/stream.mkv?Static=true"
            ),
            "https://emby.hills.com:8920/emby/Videos/1/stream.mkv?Static=true"
        );
        // 绝对 URL 原样返回
        assert_eq!(
            join_server_relative_url(
                "https://emby.hills.com:8920/emby",
                "https://cdn.example.com/v.mp4"
            ),
            "https://cdn.example.com/v.mp4"
        );
    }
}
