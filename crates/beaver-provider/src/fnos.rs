use async_trait::async_trait;
use beaver_core::{
    AuthSession, ExternalSubtitleTrack, ItemQuery, MediaDetail, MediaItem, MediaKind, MediaLibrary,
    MediaSourceInfo, PagedResult, PlaybackInfo, PlaybackQuality, PlaybackResolveOptions,
    ProgressReport, ProviderKind, SeasonInfo, ServerConfig, ServerCredentials, SeriesTree,
    SkipSegment,
};
use beaver_net::{HttpClientPool, StrmResolver};
use md5::{Digest, Md5};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::traits::{MediaProvider, ProviderError};

/// 飞牛影视 (`trim.media`) 请求签名器
/// 采用独立封装与可配置盐值，隔离 fnOS 私有协议变更影响半径。
#[derive(Debug, Clone)]
pub struct FnosAuthSigner {
    pub client_name: String,
    pub client_version: String,
    pub salt: String,
}

impl Default for FnosAuthSigner {
    fn default() -> Self {
        Self {
            client_name: "Beaver".to_string(),
            client_version: env!("CARGO_PKG_VERSION").to_string(),
            salt: "trim_media_v1".to_string(),
        }
    }
}

impl FnosAuthSigner {
    /// 计算 `authx` 签名标头：`nonce=<n>&timestamp=<ts>&sign=<md5>`
    pub fn build_authx(&self, pathname: &str, body_bytes: &[u8]) -> String {
        let nonce = Uuid::new_v4().simple().to_string();
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let body_hash = hex::encode(Md5::digest(body_bytes));
        let raw = format!("{}_{pathname}_{nonce}_{timestamp}_{body_hash}", self.salt);
        let sign = hex::encode(Md5::digest(raw.as_bytes()));
        format!("nonce={nonce}&timestamp={timestamp}&sign={sign}")
    }
}

/// 飞牛影视 (`trim.media`) 独立适配层
/// - 宽松容错 JSON 反序列化（兼容 `guid`/`id`、`title`/`name`、`poster`/`cover` 与嵌套 `data`）
/// - 为每条外挂字幕独立绑定 `http_headers`（完整对齐原版飞牛独立 Header 字幕加载语义）
pub struct FnosProvider {
    server: ServerConfig,
    base_url: String,
    route_id: Option<String>,
    pool: HttpClientPool,
    signer: FnosAuthSigner,
}

impl FnosProvider {
    pub fn new(
        server: ServerConfig,
        base_url: String,
        route_id: Option<String>,
        pool: HttpClientPool,
    ) -> Self {
        Self {
            server,
            base_url: ServerConfig::normalize_base_url(&base_url),
            route_id,
            pool,
            signer: FnosAuthSigner::default(),
        }
    }

    pub fn with_signer(mut self, signer: FnosAuthSigner) -> Self {
        self.signer = signer;
        self
    }

    fn base_headers(&self, pathname: &str, body_bytes: &[u8]) -> Vec<(String, String)> {
        let mut headers = vec![
            ("X-Trim-Client".to_string(), self.signer.client_name.clone()),
            (
                "X-Trim-Client-Version".to_string(),
                self.signer.client_version.clone(),
            ),
            ("authx".to_string(), self.signer.build_authx(pathname, body_bytes)),
        ];
        if !self.server.access_token.is_empty() {
            headers.push(("Authorization".to_string(), self.server.access_token.clone()));
            headers.push((
                "Cookie".to_string(),
                format!("fn_token={}", self.server.access_token),
            ));
        }
        headers
    }

    fn subtitle_headers(&self) -> Vec<(String, String)> {
        let mut headers = vec![
            ("X-Trim-Client".to_string(), self.signer.client_name.clone()),
            (
                "X-Trim-Client-Version".to_string(),
                self.signer.client_version.clone(),
            ),
            (
                "User-Agent".to_string(),
                self.pool.request_identity().user_agent().to_string(),
            ),
        ];
        if !self.server.access_token.is_empty() {
            headers.push(("Authorization".to_string(), self.server.access_token.clone()));
            headers.push((
                "Cookie".to_string(),
                format!("fn_token={}", self.server.access_token),
            ));
        }
        headers
    }

    async fn get_json(&self, path: &str) -> Result<Value, ProviderError> {
        let client = self.pool.client_for_server(&self.server)?;
        let pathname = path.split('?').next().unwrap_or(path);
        let mut req = client.get(format!("{}{path}", self.base_url));
        for (k, v) in self.base_headers(pathname, b"") {
            req = req.header(k, v);
        }
        let resp = req.send().await?;
        parse_fnos_response(resp).await
    }

    async fn post_json(&self, path: &str, body: &Value) -> Result<Value, ProviderError> {
        let client = self.pool.client_for_server(&self.server)?;
        let bytes = serde_json::to_vec(body).map_err(|e| ProviderError::Parse(e.to_string()))?;
        let pathname = path.split('?').next().unwrap_or(path);
        let mut req = client
            .post(format!("{}{path}", self.base_url))
            .header("Content-Type", "application/json")
            .body(bytes.clone());
        for (k, v) in self.base_headers(pathname, &bytes) {
            req = req.header(k, v);
        }
        let resp = req.send().await?;
        parse_fnos_response(resp).await
    }

    fn resolve_url(&self, raw: &str) -> String {
        if raw.starts_with("http://") || raw.starts_with("https://") {
            raw.to_string()
        } else if raw.starts_with('/') {
            format!("{}{raw}", self.base_url)
        } else {
            format!("{}/{raw}", self.base_url)
        }
    }

    fn map_item(&self, val: &Value) -> Option<MediaItem> {
        let id = first_str(val, &["guid", "item_guid", "id"])?;
        let title = first_str(val, &["title", "name"]).unwrap_or_else(|| "未命名".to_string());
        let type_str = first_str(val, &["type", "item_type", "media_type"])
            .unwrap_or_default()
            .to_ascii_lowercase();
        let kind = match type_str.as_str() {
            "tv" | "series" | "show" => MediaKind::Series,
            "episode" | "ep" => MediaKind::Episode,
            "season" => MediaKind::Season,
            "video" => MediaKind::Video,
            "channel" | "live" => MediaKind::Channel,
            "boxset" | "collection" => MediaKind::BoxSet,
            "person" | "actor" => MediaKind::Person,
            _ => MediaKind::Movie,
        };
        let poster_url = first_str(val, &["poster", "poster_url", "cover", "img"])
            .map(|p| self.resolve_url(&p));
        let backdrop_url = first_str(val, &["backdrop", "backdrop_url", "fanart"])
            .map(|p| self.resolve_url(&p));
        let still_url = if kind == MediaKind::Episode {
            first_str(
                val,
                &[
                    "still",
                    "still_url",
                    "still_path",
                    "thumb",
                    "thumbnail",
                    "poster",
                    "poster_url",
                    "cover",
                    "img",
                ],
            )
            .map(|p| self.resolve_url(&p))
        } else {
            None
        };
        let logo_url = first_str(val, &["logo", "logo_url"]).map(|p| self.resolve_url(&p));
        let genres = val
            .get("genres")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        Some(MediaItem {
            id,
            server_id: self.server.id.clone(),
            server_name: self.server.name.clone(),
            provider_kind: ProviderKind::FnOs,
            title,
            original_title: first_str(val, &["original_title"]),
            kind,
            year: first_i32(val, &["year", "release_year"]),
            community_rating: first_f64(val, &["vote_average", "rating", "score"]).map(|v| v as f32),
            overview: first_str(val, &["overview", "summary", "desc"]).unwrap_or_default(),
            poster_url,
            backdrop_url,
            still_url,
            logo_url,
            official_rating: first_str(val, &["rating_level", "official_rating", "mpaa"]),
            genres,
            tmdb_id: first_str(val, &["tmdb_id"]),
            imdb_id: first_str(val, &["imdb_id"]),
            position_sec: first_f64(val, &["ts", "position_sec", "watched_sec"]).unwrap_or(0.0),
            duration_sec: first_f64(val, &["duration", "duration_sec", "runtime"]).unwrap_or(0.0),
            played: val
                .get("watched")
                .or_else(|| val.get("played"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            favorite: val
                .get("favorite")
                .or_else(|| val.get("is_favorite"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            resolution_tag: first_str(val, &["resolution", "quality", "res_tag"]),
            series_id: first_str(val, &["parent_guid", "series_id", "tv_guid"]),
            series_name: first_str(val, &["parent_title", "series_name"]),
            season_number: first_i32(val, &["season_number", "season"]),
            episode_number: first_i32(val, &["episode_number", "episode", "index"]),
            date_created: first_str(val, &["date_created", "created_at", "add_time"]),
            premiere_date: first_str(val, &["premiere_date", "release_date", "air_date"]),
            last_played_at: first_str(
                val,
                &["last_played_at", "last_played_date", "watched_at", "play_time"],
            ),
            extra_sources: Vec::new(),
        })
    }
}

#[async_trait]
impl MediaProvider for FnosProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::FnOs
    }

    fn server_id(&self) -> &str {
        &self.server.id
    }

    fn server_name(&self) -> &str {
        &self.server.name
    }

    async fn authenticate(&self, creds: &ServerCredentials) -> Result<AuthSession, ProviderError> {
        match creds {
            ServerCredentials::Password { username, password } => {
                let data = self
                    .post_json(
                        "/v/api/v1/login",
                        &json!({
                            "username": username,
                            "password": password,
                        }),
                    )
                    .await?;
                let token = first_str(&data, &["token", "access_token", "session"])
                    .ok_or_else(|| ProviderError::Auth("飞牛登录响应缺少 token".into()))?;
                let uid = first_str(&data, &["user_id", "uid", "id"])
                    .unwrap_or_else(|| username.clone());
                let uname =
                    first_str(&data, &["username", "name"]).unwrap_or_else(|| username.clone());
                Ok(AuthSession {
                    user_id: uid,
                    username: uname,
                    access_token: token,
                    server_name: first_str(&data, &["server_name"]),
                })
            }
            ServerCredentials::ApiKey { api_key, user_id } => Ok(AuthSession {
                user_id: user_id.clone().unwrap_or_else(|| "fnos-token".into()),
                username: "Token User".into(),
                access_token: api_key.clone(),
                server_name: None,
            }),
        }
    }

    async fn ping(&self) -> Result<(), ProviderError> {
        let client = self.pool.client_for_server(&self.server)?;
        let resp = client
            .get(format!("{}/v/api/v1/sys/info", self.base_url))
            .send()
            .await?;
        if resp.status().as_u16() < 500 {
            Ok(())
        } else {
            Err(ProviderError::HttpStatus {
                status: resp.status().as_u16(),
                message: "飞牛影视探测失败".into(),
            })
        }
    }

    async fn get_libraries(&self) -> Result<Vec<MediaLibrary>, ProviderError> {
        let data = self.get_json("/v/api/v1/mdb/list").await?;
        let arr = extract_list(&data);
        Ok(arr
            .into_iter()
            .filter_map(|v| {
                let id = first_str(v, &["guid", "id"])?;
                let name = first_str(v, &["name", "title"]).unwrap_or_else(|| "媒体库".into());
                let collection_type =
                    first_str(v, &["category", "type"]).unwrap_or_else(|| "mixed".into());
                let poster_url = first_str(v, &["poster", "cover"]).map(|p| self.resolve_url(&p));
                Some(MediaLibrary {
                    id,
                    server_id: self.server.id.clone(),
                    name,
                    collection_type,
                    poster_url,
                })
            })
            .collect())
    }

    async fn get_resume_items(&self, limit: usize) -> Result<Vec<MediaItem>, ProviderError> {
        let data = self
            .get_json(&format!("/v/api/v1/item/list?tab=continue&limit={limit}"))
            .await?;
        Ok(extract_list(&data)
            .into_iter()
            .filter_map(|v| self.map_item(v))
            .collect())
    }

    async fn get_latest_items(
        &self,
        library_id: &str,
        limit: usize,
    ) -> Result<Vec<MediaItem>, ProviderError> {
        let data = self
            .post_json(
                "/v/api/v1/item/list",
                &json!({
                    "mdb_guid": library_id,
                    "page": 1,
                    "page_size": limit,
                    "sort": "created_desc"
                }),
            )
            .await?;
        Ok(extract_list(&data)
            .into_iter()
            .filter_map(|v| self.map_item(v))
            .collect())
    }

    async fn query_items(&self, query: &ItemQuery) -> Result<PagedResult<MediaItem>, ProviderError> {
        let page = (query.start_index / query.limit.max(1)) + 1;
        let data = self
            .post_json(
                "/v/api/v1/item/list",
                &json!({
                    "mdb_guid": query.library_id,
                    "keyword": query.search_term,
                    "page": page,
                    "page_size": query.limit,
                    "genre": query.genre,
                    "year": query.year,
                    "only_unplayed": query.only_unplayed,
                    "only_favorite": query.only_favorite,
                }),
            )
            .await?;
        let mut items: Vec<MediaItem> = extract_list(&data)
            .into_iter()
            .filter_map(|v| self.map_item(v))
            .collect();
        let mut total = data
            .get("total")
            .and_then(Value::as_u64)
            .map(|v| v as usize)
            .unwrap_or(items.len());
        if let Some(kind) = query.media_kind {
            items.retain(|i| i.kind == kind);
            total = items.len();
        }
        Ok(PagedResult {
            items,
            total_count: total,
        })
    }

    async fn search(&self, keyword: &str, limit: usize) -> Result<Vec<MediaItem>, ProviderError> {
        let query = ItemQuery {
            search_term: Some(keyword.to_string()),
            limit,
            ..Default::default()
        };
        Ok(self.query_items(&query).await?.items)
    }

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

    async fn get_item_detail(&self, item_id: &str) -> Result<MediaDetail, ProviderError> {
        let data = self
            .get_json(&format!("/v/api/v1/item/detail?item_guid={item_id}"))
            .await?;
        let item = self
            .map_item(&data)
            .ok_or_else(|| ProviderError::Parse("飞牛详情缺少 guid/id".into()))?;
        let genres = data
            .get("genres")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let mut gallery_images = Vec::new();
        if let Some(bg) = item.backdrop_url.clone().filter(|u| !u.is_empty()) {
            gallery_images.push(beaver_core::GalleryImageInfo {
                url: bg,
                is_landscape: true,
                label: "剧照".into(),
            });
        }
        if let Some(poster) = item.poster_url.clone().filter(|u| !u.is_empty()) {
            gallery_images.push(beaver_core::GalleryImageInfo {
                url: poster,
                is_landscape: false,
                label: "海报".into(),
            });
        }
        Ok(MediaDetail {
            item,
            tagline: first_str(&data, &["tagline"]),
            genres,
            studios: Vec::new(),
            people: Vec::new(),
            media_sources: vec![MediaSourceInfo {
                id: item_id.to_string(),
                name: "飞牛原画直链".into(),
                container: "mkv".into(),
                size_bytes: None,
                bitrate: None,
                is_remote_strm: false,
                direct_stream_url: None,
                streams: Vec::new(),
            }],
            chapters: Vec::new(),
            date_created: None,
            gallery_images,
            external_links: Vec::new(),
        })
    }

    async fn get_seasons_and_episodes(&self, series_id: &str) -> Result<SeriesTree, ProviderError> {
        let data = self
            .get_json(&format!("/v/api/v1/item/episodes?item_guid={series_id}"))
            .await?;
        let mut grouped: std::collections::BTreeMap<i32, Vec<MediaItem>> =
            std::collections::BTreeMap::new();
        for ep in extract_list(&data) {
            if let Some(item) = self.map_item(ep) {
                let snum = item.season_number.unwrap_or(1);
                grouped.entry(snum).or_default().push(item);
            }
        }
        let seasons = grouped
            .iter()
            .map(|(snum, eps)| SeasonInfo {
                id: format!("{series_id}-s{snum}"),
                name: format!("第 {snum} 季"),
                season_number: *snum,
                episode_count: eps.len(),
            })
            .collect();
        Ok(SeriesTree {
            seasons,
            episodes_by_season: grouped.into_iter().collect(),
        })
    }

    async fn resolve_playback(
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

    async fn resolve_playback_with_options(
        &self,
        item_id: &str,
        _media_source_id: Option<&str>,
        opts: &PlaybackResolveOptions,
    ) -> Result<PlaybackInfo, ProviderError> {
        let data = self
            .post_json("/v/api/v1/play/info", &json!({ "item_guid": item_id }))
            .await?;
        let raw_url = first_str(&data, &["url", "play_url", "stream_url", "direct_url"])
            .map(|u| self.resolve_url(&u))
            .ok_or_else(|| ProviderError::Parse("飞牛 play/info 未返回播放地址".into()))?;

        let base_headers = self.subtitle_headers();
        let no_redirect = self.pool.no_redirect_client_for_server(&self.server)?;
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

        // 飞牛外挂字幕独立携带 Authorization / Cookie / X-Trim-Client Header
        let sub_headers = self.subtitle_headers();
        let external_subtitles = data
            .get("subtitles")
            .or_else(|| data.get("external_subtitles"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| {
                        let url = first_str(s, &["url", "src", "path"])
                            .map(|u| self.resolve_url(&u))?;
                        let title = first_str(s, &["title", "name", "label"])
                            .unwrap_or_else(|| "飞牛外挂字幕".into());
                        let language = first_str(s, &["lang", "language"]);
                        let codec =
                            first_str(s, &["format", "codec"]).unwrap_or_else(|| "ass".into());
                        // 若服务端为该字幕返回了专属 token/cookie，合并覆盖
                        let mut per_sub_headers = sub_headers.clone();
                        if let Some(hdrs) = s.get("headers").and_then(Value::as_object) {
                            for (k, v) in hdrs {
                                if let Some(vs) = v.as_str() {
                                    per_sub_headers.retain(|(ek, _)| !ek.eq_ignore_ascii_case(k));
                                    per_sub_headers.push((k.clone(), vs.to_string()));
                                }
                            }
                        }
                        Some(ExternalSubtitleTrack {
                            title,
                            language,
                            codec,
                            url,
                            http_headers: per_sub_headers,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        Ok(PlaybackInfo {
            media_url: resolved.final_url,
            http_headers: resolved.http_headers,
            is_strm_redirect: resolved.redirected,
            is_transcoding: false,
            active_quality: PlaybackQuality::Original,
            external_subtitles,
            start_position_sec: first_f64(&data, &["ts", "position_sec"]).unwrap_or(0.0),
            route_id: self.route_id.clone(),
            media_source_id: Some(item_id.to_string()),
        })
    }

    async fn report_progress(&self, report: &ProgressReport) -> Result<(), ProviderError> {
        let _ = self
            .post_json(
                "/v/api/v1/play/record",
                &json!({
                    "item_guid": report.item_id,
                    "ts": report.position_sec.max(0.0) as i64,
                    "duration": report.duration_sec.max(0.0) as i64,
                    "paused": report.paused,
                    "stopped": report.is_stopped,
                }),
            )
            .await;
        Ok(())
    }

    async fn toggle_played(&self, item_id: &str, played: bool) -> Result<(), ProviderError> {
        let _ = self
            .post_json(
                "/v/api/v1/item/watched",
                &json!({ "item_guid": item_id, "watched": played }),
            )
            .await?;
        Ok(())
    }

    async fn toggle_favorite(&self, item_id: &str, favorite: bool) -> Result<(), ProviderError> {
        let _ = self
            .post_json(
                "/v/api/v1/item/favorite",
                &json!({ "item_guid": item_id, "favorite": favorite }),
            )
            .await?;
        Ok(())
    }

    async fn get_intro_segments(&self, _item_id: &str) -> Result<Vec<SkipSegment>, ProviderError> {
        Ok(Vec::new())
    }
}

async fn parse_fnos_response(resp: reqwest::Response) -> Result<Value, ProviderError> {
    let status = resp.status();
    if !status.is_success() {
        let msg = resp.text().await.unwrap_or_default();
        return Err(ProviderError::HttpStatus {
            status: status.as_u16(),
            message: msg,
        });
    }
    let val: Value = resp
        .json()
        .await
        .map_err(|e| ProviderError::Parse(e.to_string()))?;
    // 飞牛接口常返回 { "code": 0, "data": ... } 包裹层
    if let Some(code) = val.get("code").and_then(Value::as_i64)
        && code != 0
    {
        let msg = val
            .get("msg")
            .or_else(|| val.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("未知错误");
        return Err(ProviderError::HttpStatus {
            status: code.clamp(400, 599) as u16,
            message: msg.to_string(),
        });
    }
    Ok(val.get("data").cloned().unwrap_or(val))
}

fn extract_list(val: &Value) -> Vec<&Value> {
    if let Some(arr) = val.as_array() {
        return arr.iter().collect();
    }
    for key in ["list", "items", "data", "episodes"] {
        if let Some(arr) = val.get(key).and_then(Value::as_array) {
            return arr.iter().collect();
        }
    }
    Vec::new()
}

fn first_str(val: &Value, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(v) = val.get(*k) {
            if let Some(s) = v.as_str()
                && !s.is_empty()
            {
                return Some(s.to_string());
            }
            if let Some(n) = v.as_i64() {
                return Some(n.to_string());
            }
        }
    }
    None
}

fn first_i32(val: &Value, keys: &[&str]) -> Option<i32> {
    for k in keys {
        if let Some(n) = val.get(*k).and_then(Value::as_i64) {
            return i32::try_from(n).ok();
        }
    }
    None
}

fn first_f64(val: &Value, keys: &[&str]) -> Option<f64> {
    for k in keys {
        if let Some(n) = val.get(*k).and_then(Value::as_f64) {
            return Some(n);
        }
    }
    None
}
