use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

use crate::model::DanmakuPool;
use crate::parser::{DanmakuError, parse_bilibili_xml, parse_dandanplay_json};

const DANDANPLAY_BASE: &str = "https://api.dandanplay.net";

/// 弹弹play 开放平台 v2 签名凭证（AppId + AppSecret）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DandanAuth {
    pub app_id: String,
    pub app_secret: String,
}

impl DandanAuth {
    pub fn new(app_id: impl Into<String>, app_secret: impl Into<String>) -> Self {
        Self {
            app_id: app_id.into().trim().to_string(),
            app_secret: app_secret.into().trim().to_string(),
        }
    }

    pub fn is_valid(&self) -> bool {
        !self.app_id.is_empty() && !self.app_secret.is_empty()
    }

    /// 按弹弹play 官方 v2 规范计算签名头：
    /// `X-Signature = Base64(SHA256(AppId + Timestamp + Path.toLowerCase() + AppSecret))`
    pub fn sign_headers(&self, path: &str, timestamp_sec: u64) -> [(&'static str, String); 3] {
        let normalized_path = if path.starts_with('/') {
            path.to_ascii_lowercase()
        } else {
            format!("/{}", path.to_ascii_lowercase())
        };
        let ts = timestamp_sec.to_string();
        let raw = format!("{}{ts}{normalized_path}{}", self.app_id, self.app_secret);
        let digest = Sha256::digest(raw.as_bytes());
        let signature = base64_encode(&digest);
        [
            ("X-AppId", self.app_id.clone()),
            ("X-Timestamp", ts),
            ("X-Signature", signature),
        ]
    }
}

/// 弹幕查询参数（包含剧名、季号与集号以便精确匹配多季番剧）
#[derive(Debug, Clone, Default)]
pub struct DanmakuQuery {
    pub keyword: String,
    pub season_num: Option<u32>,
    pub episode_num: Option<u32>,
}

/// 纯 Rust RFC 4648 标准 Base64 编码（避免额外引入 base64 依赖）
fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut chunks = input.chunks_exact(3);
    for chunk in &mut chunks {
        let n = ((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[2] as u32);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        out.push(TABLE[(n & 0x3F) as usize] as char);
    }
    match chunks.remainder() {
        [a] => {
            let n = (*a as u32) << 16;
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push('=');
            out.push('=');
        }
        [a, b] => {
            let n = ((*a as u32) << 16) | ((*b as u32) << 8);
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

/// 归一化自定义 `danmu_api` 地址：去除空白、末尾 `/` 与误填的 `/api/v2` 后缀
pub fn normalize_danmu_base_url(raw: &str) -> String {
    let mut s = raw.trim().trim_end_matches('/').to_string();
    if s.len() >= 7 && s[s.len() - 7..].eq_ignore_ascii_case("/api/v2") {
        s.truncate(s.len() - 7);
        s = s.trim_end_matches('/').to_string();
    }
    s
}

/// 清洗搜索关键词：剥离年份括号、画质标签及误带入的集数后缀，提升匹配命中率
pub fn clean_danmaku_keyword(raw: &str) -> String {
    static RE_YEAR_PAREN: OnceLock<Regex> = OnceLock::new();
    static RE_QUALITY_BRACKET: OnceLock<Regex> = OnceLock::new();
    static RE_EP_SUFFIX: OnceLock<Regex> = OnceLock::new();
    static RE_QUALITY_TAIL: OnceLock<Regex> = OnceLock::new();

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let re_year = RE_YEAR_PAREN
        .get_or_init(|| Regex::new(r"\s*[\(（](?:19|20)\d{2}[\)）]\s*$").unwrap());
    let re_bracket = RE_QUALITY_BRACKET.get_or_init(|| {
        Regex::new(
            r"(?i)\s*[\[【][^\]】]*(?:1080p|2160p|720p|4k|8k|hdr|dv|dolby|hevc|x265|x264|web-dl|bluray|bdrip|remux)[^\]】]*[\]】]\s*",
        )
        .unwrap()
    });
    let re_ep = RE_EP_SUFFIX.get_or_init(|| {
        Regex::new(r"(?i)\s*(?:[-–—]\s*)?(?:s\d{1,2}e\d{1,3}|第\s*\d{1,4}\s*[话集期]|ep?\s*\d{1,3})\s*$")
            .unwrap()
    });
    let re_tail = RE_QUALITY_TAIL
        .get_or_init(|| Regex::new(r"(?i)\s+(?:2160p|1080p|720p|4k|hdr10\+?|hdr|dv|sdr)$").unwrap());

    let mut cur = trimmed.to_string();
    for _ in 0..3 {
        let next = re_bracket.replace_all(&cur, " ").to_string();
        let next = re_ep.replace(&next, "").to_string();
        let next = re_year.replace(&next, "").to_string();
        let next = re_tail.replace(&next, "").to_string();
        let next = next.trim().to_string();
        if next == cur || next.is_empty() {
            break;
        }
        cur = next;
    }

    if cur.is_empty() {
        trimmed.to_string()
    } else {
        cur
    }
}

/// 弹幕 HTTP 客户端（支持弹弹play 开放协议 v2 签名认证、自定义 `danmu_api` 与代理）
#[derive(Clone)]
pub struct DanmakuClient {
    http: reqwest::Client,
    auth: Option<DandanAuth>,
}

impl Default for DanmakuClient {
    fn default() -> Self {
        Self::new()
    }
}

impl DanmakuClient {
    pub fn new() -> Self {
        Self::with_options(None, None)
    }

    /// 构造带可选弹弹play v2 签名凭证与代理地址的弹幕客户端
    pub fn with_options(auth: Option<DandanAuth>, proxy_url: Option<&str>) -> Self {
        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent(concat!("Beaver/", env!("CARGO_PKG_VERSION"), " (Windows)"));
        if let Some(p) = proxy_url.map(str::trim).filter(|s| !s.is_empty())
            && let Ok(proxy) = reqwest::Proxy::all(p)
        {
            builder = builder.proxy(proxy);
        }
        let http = builder.build().unwrap_or_else(|_| reqwest::Client::new());
        let valid_auth = auth.filter(DandanAuth::is_valid);
        Self {
            http,
            auth: valid_auth,
        }
    }

    /// 从自定义 `danmu_api` 兼容服务拉取弹幕（兼容 JSON 与 XML 返回）
    pub async fn fetch_from_custom_api(
        &self,
        base_url: &str,
        keyword: &str,
        episode_num: Option<u32>,
    ) -> Result<DanmakuPool, DanmakuError> {
        self.fetch_from_custom_api_query(
            base_url,
            &DanmakuQuery {
                keyword: keyword.to_string(),
                season_num: None,
                episode_num,
            },
        )
        .await
    }

    /// 从自定义 `danmu_api` 按完整查询（剧名/季号/集号）拉取弹幕
    pub async fn fetch_from_custom_api_query(
        &self,
        base_url: &str,
        query: &DanmakuQuery,
    ) -> Result<DanmakuPool, DanmakuError> {
        let normalized = normalize_danmu_base_url(base_url);
        if normalized.is_empty() {
            return Err(DanmakuError::NotFound);
        }
        self.fetch_dandan_compatible_query(&normalized, query, "danmu_api", false)
            .await
    }

    /// 从弹弹play 开放 API v2 拉取弹幕
    pub async fn fetch_from_dandanplay(
        &self,
        keyword: &str,
        episode_num: Option<u32>,
    ) -> Result<DanmakuPool, DanmakuError> {
        self.fetch_from_dandanplay_query(&DanmakuQuery {
            keyword: keyword.to_string(),
            season_num: None,
            episode_num,
        })
        .await
    }

    /// 从弹弹play 开放 API v2 按完整查询（剧名/季号/集号）拉取弹幕
    pub async fn fetch_from_dandanplay_query(
        &self,
        query: &DanmakuQuery,
    ) -> Result<DanmakuPool, DanmakuError> {
        self.fetch_dandan_compatible_query(DANDANPLAY_BASE, query, "弹弹play", true)
            .await
    }

    /// 测试弹弹play 开放 API v2 签名凭证连通性（返回命中的剧集/条目数）
    pub async fn test_dandanplay_connection(&self) -> Result<usize, DanmakuError> {
        if self.auth.as_ref().is_none_or(|a| !a.is_valid()) {
            return Err(DanmakuError::AuthRequired);
        }
        let mut url = Url::parse(&format!("{DANDANPLAY_BASE}/api/v2/search/anime"))
            .map_err(|e| DanmakuError::Json(format!("无效的弹幕 API 地址: {e}")))?;
        url.query_pairs_mut().append_pair("keyword", "葬送的芙莉莲");
        let resp = self.send_get(&url, true).await?;
        let val: Value = resp.json().await?;
        check_api_success(&val)?;
        let cnt = val
            .get("animes")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        Ok(cnt)
    }

    /// 测试自定义 `danmu_api` 地址连通性（返回命中的条目数）
    pub async fn test_custom_api_connection(&self, base_url: &str) -> Result<usize, DanmakuError> {
        let normalized = normalize_danmu_base_url(base_url);
        if normalized.is_empty() {
            return Err(DanmakuError::Json("请填写有效的 danmu_api 地址".into()));
        }
        let mut url = Url::parse(&format!("{normalized}/api/v2/search/episodes"))
            .map_err(|e| DanmakuError::Json(format!("无效的弹幕 API 地址: {e}")))?;
        url.query_pairs_mut().append_pair("anime", "葬送的芙莉莲");
        let resp = self.send_get(&url, false).await?;
        let val: Value = resp.json().await?;
        check_api_success(&val)?;
        let cnt = val
            .get("animes")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        Ok(cnt)
    }

    async fn send_get(&self, url: &Url, sign: bool) -> Result<reqwest::Response, DanmakuError> {
        let mut req = self.http.get(url.clone()).header("Accept", "application/json");
        if sign {
            let Some(auth) = self.auth.as_ref().filter(|a| a.is_valid()) else {
                return Err(DanmakuError::AuthRequired);
            };
            let now_ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            for (k, v) in auth.sign_headers(url.path(), now_ts) {
                req = req.header(k, v);
            }
        }
        let resp = req.send().await?;
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let err_header = resp
            .headers()
            .get("x-error-message")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let body = resp.text().await.unwrap_or_default();
        let message = err_header
            .or_else(|| extract_error_message(&body))
            .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
        if matches!(status.as_u16(), 401 | 403) {
            Err(DanmakuError::AuthFailed(message))
        } else {
            Err(DanmakuError::ApiStatus {
                status: status.as_u16(),
                message,
            })
        }
    }

    async fn fetch_dandan_compatible_query(
        &self,
        base_url: &str,
        query: &DanmakuQuery,
        source_label: &str,
        require_auth: bool,
    ) -> Result<DanmakuPool, DanmakuError> {
        if require_auth && self.auth.as_ref().is_none_or(|a| !a.is_valid()) {
            return Err(DanmakuError::AuthRequired);
        }
        let cleaned = clean_danmaku_keyword(&query.keyword);
        if cleaned.is_empty() {
            return Err(DanmakuError::NotFound);
        }

        // 步骤 A：优先调用 /api/v2/search/episodes（不强传 episode 参数，交由本地多季+集数智能评分挑选）
        let mut search_url = Url::parse(&format!("{base_url}/api/v2/search/episodes"))
            .map_err(|e| DanmakuError::Json(format!("无效的弹幕 API 地址: {e}")))?;
        search_url.query_pairs_mut().append_pair("anime", &cleaned);

        let search_resp = self.send_get(&search_url, require_auth).await?;
        let search_json: Value = search_resp.json().await?;
        check_api_success(&search_json)?;

        let mut episode_id =
            pick_episode_id_smart(&search_json, &cleaned, query.season_num, query.episode_num);

        // 步骤 B（回退）：search/episodes 未命中时，尝试 /api/v2/search/anime + /api/v2/bangumi/{id}
        if episode_id.is_none() {
            episode_id = self
                .fallback_match_via_bangumi(base_url, &cleaned, query, require_auth)
                .await
                .unwrap_or(None);
        }

        let Some(ep_id) = episode_id else {
            return Err(DanmakuError::NotFound);
        };

        // 步骤 C：拉取弹幕（开启 chConvert=1 繁转简）
        let comment_url = Url::parse(&format!(
            "{base_url}/api/v2/comment/{ep_id}?withRelated=true&chConvert=1"
        ))
        .map_err(|e| DanmakuError::Json(format!("无效的弹幕 URL: {e}")))?;
        let comment_resp = self.send_get(&comment_url, require_auth).await?;
        let body = comment_resp.text().await?;
        let trimmed = body.trim_start();
        let mut comments = if trimmed.starts_with('<') {
            parse_bilibili_xml(trimmed)
        } else {
            parse_dandanplay_json(trimmed)?
        };
        for c in &mut comments {
            c.source = source_label.to_string();
        }
        Ok(DanmakuPool {
            source_name: source_label.to_string(),
            comments,
        })
    }

    async fn fallback_match_via_bangumi(
        &self,
        base_url: &str,
        cleaned_kw: &str,
        query: &DanmakuQuery,
        require_auth: bool,
    ) -> Result<Option<i64>, DanmakuError> {
        let mut anime_url = Url::parse(&format!("{base_url}/api/v2/search/anime"))
            .map_err(|e| DanmakuError::Json(format!("无效的弹幕 API 地址: {e}")))?;
        anime_url
            .query_pairs_mut()
            .append_pair("keyword", cleaned_kw);
        let resp = self.send_get(&anime_url, require_auth).await?;
        let val: Value = resp.json().await?;
        check_api_success(&val)?;
        let Some(animes) = val.get("animes").and_then(Value::as_array) else {
            return Ok(None);
        };
        let best_anime_id = animes
            .iter()
            .filter_map(|a| {
                let id = a.get("animeId").and_then(Value::as_i64)?;
                let title = a.get("animeTitle").and_then(Value::as_str).unwrap_or("");
                let score = score_anime_title(title, cleaned_kw, query.season_num);
                Some((score, id))
            })
            .max_by_key(|(score, _)| *score)
            .map(|(_, id)| id);

        let Some(anime_id) = best_anime_id else {
            return Ok(None);
        };
        let bangumi_url = Url::parse(&format!("{base_url}/api/v2/bangumi/{anime_id}"))
            .map_err(|e| DanmakuError::Json(format!("无效的番剧详情 URL: {e}")))?;
        let b_resp = self.send_get(&bangumi_url, require_auth).await?;
        let b_val: Value = b_resp.json().await?;
        check_api_success(&b_val)?;
        let Some(episodes) = b_val
            .get("bangumi")
            .and_then(|b| b.get("episodes"))
            .and_then(Value::as_array)
        else {
            return Ok(None);
        };
        Ok(pick_episode_from_list(episodes, query.episode_num))
    }
}

fn check_api_success(val: &Value) -> Result<(), DanmakuError> {
    if val.get("success").and_then(Value::as_bool) == Some(false) {
        let msg = val
            .get("errorMessage")
            .and_then(Value::as_str)
            .unwrap_or("接口返回失败")
            .to_string();
        return Err(DanmakuError::ApiStatus {
            status: 200,
            message: msg,
        });
    }
    Ok(())
}

fn extract_error_message(body: &str) -> Option<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed)
        && let Some(msg) = val
            .get("errorMessage")
            .or_else(|| val.get("message"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return Some(msg.to_string());
    }
    if trimmed.len() <= 160 && !trimmed.starts_with('<') {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn season_matches_title(title_lower: &str, season: u32) -> bool {
    let cn_num = match season {
        1 => "一",
        2 => "二",
        3 => "三",
        4 => "四",
        5 => "五",
        6 => "六",
        7 => "七",
        8 => "八",
        9 => "九",
        10 => "十",
        _ => "",
    };
    title_lower.contains(&format!("第{season}季"))
        || (!cn_num.is_empty() && title_lower.contains(&format!("第{cn_num}季")))
        || title_lower.contains(&format!("season {season}"))
        || title_lower.contains(&format!("season{season}"))
        || title_lower.contains(&format!("s{season}"))
        || (season == 2 && (title_lower.contains(" 2") || title_lower.ends_with("2")))
}

fn score_anime_title(anime_title: &str, keyword: &str, desired_season: Option<u32>) -> i32 {
    let t = anime_title.trim().to_lowercase();
    let k = keyword.trim().to_lowercase();
    let mut score = 0;
    if t == k {
        score += 100;
    } else if t.starts_with(&k) {
        score += 60;
    } else if t.contains(&k) {
        score += 40;
    }
    if let Some(s) = desired_season {
        if s == 1 {
            let looks_sequel = season_matches_title(&t, 2)
                || season_matches_title(&t, 3)
                || season_matches_title(&t, 4);
            if looks_sequel {
                score -= 25;
            } else {
                score += 15;
            }
        } else if season_matches_title(&t, s) {
            score += 45;
        } else {
            score -= 15;
        }
    }
    score
}

fn pick_episode_id_smart(
    search_json: &Value,
    keyword: &str,
    desired_season: Option<u32>,
    desired_ep: Option<u32>,
) -> Option<i64> {
    let animes = search_json.get("animes")?.as_array()?;
    let mut best: Option<(i32, i64)> = None;
    for anime in animes {
        let Some(episodes) = anime.get("episodes").and_then(Value::as_array) else {
            continue;
        };
        if episodes.is_empty() {
            continue;
        }
        let title = anime
            .get("animeTitle")
            .and_then(Value::as_str)
            .unwrap_or("");
        let base_score = score_anime_title(title, keyword, desired_season);
        if let Some(ep_id) = pick_episode_from_list(episodes, desired_ep) {
            let total = base_score;
            if best.is_none_or(|(s, _)| total > s) {
                best = Some((total, ep_id));
            }
        }
    }
    best.map(|(_, id)| id)
}

fn pick_episode_from_list(episodes: &[Value], desired_ep: Option<u32>) -> Option<i64> {
    let mut fallback: Option<i64> = None;
    let Some(want) = desired_ep else {
        return episodes
            .iter()
            .find_map(|ep| ep.get("episodeId").and_then(Value::as_i64));
    };

    let want_i64 = want as i64;
    let mut title_match: Option<i64> = None;
    let mut index_match: Option<i64> = None;

    for (idx, ep) in episodes.iter().enumerate() {
        let Some(ep_id) = ep.get("episodeId").and_then(Value::as_i64) else {
            continue;
        };
        if fallback.is_none() {
            fallback = Some(ep_id);
        }
        // 弹弹play 标准规则：episodeId = animeId * 10000 + episodeNumber（正片通常为 1..999）
        if ep_id > 0 && ep_id % 10000 == want_i64 {
            return Some(ep_id);
        }
        let title = ep
            .get("episodeTitle")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        if title_match.is_none()
            && (title.contains(&format!("第{want}话"))
                || title.contains(&format!("第{want}集"))
                || title.contains(&format!("第{want:02}话"))
                || title.contains(&format!("第{want:02}集"))
                || title.contains(&format!("ep{want}"))
                || title.contains(&format!("ep {want}"))
                || title.contains(&format!("e{want:02}")))
        {
            title_match = Some(ep_id);
        }
        if index_match.is_none() && idx + 1 == want as usize {
            index_match = Some(ep_id);
        }
    }

    title_match.or(index_match).or(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::DanmakuFilterSet;
    use crate::heatmap::compute_heatmap;
    use crate::model::{DanmakuComment, DanmakuFilterConfig, DanmakuMode};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn dandanplay_signature_matches_sha256_base64_spec() {
        let auth = DandanAuth::new("demo_app", "demo_secret");
        let headers = auth.sign_headers("/API/V2/Comment/123450001", 1_700_000_000);
        assert_eq!(headers[0], ("X-AppId", "demo_app".into()));
        assert_eq!(headers[1], ("X-Timestamp", "1700000000".into()));
        let expected_raw = "demo_app1700000000/api/v2/comment/123450001demo_secret";
        let expected_sig = base64_encode(&Sha256::digest(expected_raw.as_bytes()));
        assert_eq!(headers[2], ("X-Signature", expected_sig));
    }

    #[test]
    fn normalizes_base_url_and_cleans_keywords() {
        assert_eq!(
            normalize_danmu_base_url("https://danmu.example.com/api/v2/"),
            "https://danmu.example.com"
        );
        assert_eq!(
            normalize_danmu_base_url("https://danmu.example.com///"),
            "https://danmu.example.com"
        );
        assert_eq!(
            clean_danmaku_keyword("葬送的芙莉莲 (2023) [1080P] S01E09"),
            "葬送的芙莉莲"
        );
        assert_eq!(clean_danmaku_keyword("进击的巨人 第05话"), "进击的巨人");
    }

    #[test]
    fn pick_episode_id_handles_seasons_and_episode_id_modulo() {
        let json = serde_json::json!({
            "animes": [
                {
                    "animeTitle": "示例番剧",
                    "episodes": [
                        {"episodeId": 100010001, "episodeTitle": "第1话"},
                        {"episodeId": 100010002, "episodeTitle": "第2话"}
                    ]
                },
                {
                    "animeTitle": "示例番剧 第二季",
                    "episodes": [
                        {"episodeId": 200020001, "episodeTitle": "第1话"},
                        {"episodeId": 200020002, "episodeTitle": "第2话"}
                    ]
                }
            ]
        });
        assert_eq!(
            pick_episode_id_smart(&json, "示例番剧", Some(1), Some(2)),
            Some(100010002)
        );
        assert_eq!(
            pick_episode_id_smart(&json, "示例番剧", Some(2), Some(2)),
            Some(200020002)
        );
    }

    #[test]
    fn parses_bilibili_xml_entities_and_sorts() {
        let xml = r#"<i>
            <d p="12.5,5,25,16711680,1700000000,0,abc,1">顶部 &lt;A&amp;B&gt;</d>
            <d p="3.2,1,25,16777215,1700000000,0,def,2">&quot;开场&quot; 打卡</d>
            <d p="8.0,4,25,65280,1700000000,0,ghi,3">底部&#33;</d>
        </i>"#;
        let comments = parse_bilibili_xml(xml);
        assert_eq!(comments.len(), 3);
        assert_eq!(comments[0].mode, DanmakuMode::Scroll);
        assert_eq!(comments[0].text, "\"开场\" 打卡");
        assert_eq!(comments[1].mode, DanmakuMode::Bottom);
        assert_eq!(comments[1].text, "底部!");
        assert_eq!(comments[2].mode, DanmakuMode::Top);
        assert_eq!(comments[2].color_rgb, 0xFF0000);
        assert_eq!(comments[2].text, "顶部 <A&B>");
    }

    #[test]
    fn parses_dandanplay_json_comments() {
        let json = r#"{
            "count": 2,
            "comments": [
                {"cid": 1, "p": "15.2,1,16777215,u1", "m": "滚动测试"},
                {"cid": 2, "p": "5.0,5,65535,u2", "m": "顶部测试"}
            ]
        }"#;
        let comments = parse_dandanplay_json(json).expect("parse json failed");
        assert_eq!(comments.len(), 2);
        assert_eq!(comments[0].time_sec, 5.0);
        assert_eq!(comments[0].mode, DanmakuMode::Top);
        assert_eq!(comments[0].color_rgb, 0x00FFFF);
        assert_eq!(comments[1].text, "滚动测试");
    }

    #[test]
    fn filter_handles_keywords_regex_and_modes() {
        let cfg = DanmakuFilterConfig {
            keywords: vec!["剧透".into()],
            regex_patterns: vec![r"\d{5,}".into(), "[invalid(".into()],
            block_top: true,
            block_bottom: false,
            block_color: true,
        };
        let set = DanmakuFilterSet::compile(&cfg);
        let input = vec![
            DanmakuComment {
                time_sec: 1.0,
                mode: DanmakuMode::Scroll,
                color_rgb: 0xFFFFFF,
                text: "正常弹幕".into(),
                source: "t".into(),
            },
            DanmakuComment {
                time_sec: 2.0,
                mode: DanmakuMode::Scroll,
                color_rgb: 0xFFFFFF,
                text: "这里有剧透警告".into(),
                source: "t".into(),
            },
            DanmakuComment {
                time_sec: 3.0,
                mode: DanmakuMode::Scroll,
                color_rgb: 0xFFFFFF,
                text: "233333".into(),
                source: "t".into(),
            },
            DanmakuComment {
                time_sec: 4.0,
                mode: DanmakuMode::Top,
                color_rgb: 0xFFFFFF,
                text: "顶部弹幕".into(),
                source: "t".into(),
            },
            DanmakuComment {
                time_sec: 5.0,
                mode: DanmakuMode::Bottom,
                color_rgb: 0xFF0000,
                text: "红色底部".into(),
                source: "t".into(),
            },
        ];
        let out = set.filter_comments(&input);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "正常弹幕");
    }

    #[test]
    fn heatmap_normalizes_peaks_to_unit_range() {
        let mut comments = Vec::new();
        for i in 0..80usize {
            let t = if i < 60 {
                200.0 + (i as f64) * 0.5
            } else {
                (i - 60) as f64 * 45.0
            };
            comments.push(DanmakuComment {
                time_sec: t,
                mode: DanmakuMode::Scroll,
                color_rgb: 0xFF_FF_FF,
                text: format!("c{i}"),
                source: "unit-test".into(),
            });
        }
        let map = compute_heatmap(&comments, 1000.0, 96);
        assert_eq!(map.len(), 96);
        let max_v = map.iter().copied().fold(0.0_f32, f32::max);
        let min_v = map.iter().copied().fold(1.0_f32, f32::min);
        assert!((max_v - 1.0).abs() < 1e-4, "expected peak=1.0, got {max_v}");
        assert!(min_v >= 0.0 && min_v < max_v);
    }

    #[tokio::test]
    async fn custom_danmu_api_mock_fetch_works() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            for _ in 0..2 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let body = if req.contains("/api/v2/search/episodes") {
                    r#"{"animes":[{"episodes":[{"episodeId":9901,"episodeTitle":"第1话"}]}]}"#
                } else {
                    r#"{"comments":[{"p":"10.5,1,16777215,u","m":"模拟接口弹幕"}]}"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let client = DanmakuClient::new();
        let pool = client
            .fetch_from_custom_api(&format!("http://{addr}"), "芙莉莲", Some(1))
            .await
            .expect("mock danmu_api fetch failed");
        assert_eq!(pool.source_name, "danmu_api");
        assert_eq!(pool.comments.len(), 1);
        assert_eq!(pool.comments[0].text, "模拟接口弹幕");
    }

    #[tokio::test]
    async fn dandanplay_without_auth_returns_auth_required_and_signed_mock_succeeds() {
        // 无凭证直接返回 AuthRequired
        let unauth_client = DanmakuClient::new();
        let err = unauth_client
            .fetch_from_dandanplay("芙莉莲", Some(1))
            .await
            .unwrap_err();
        assert!(matches!(err, DanmakuError::AuthRequired));

        // 模拟需要签名头的 v2 服务端 + 403 X-Error-Message 透出
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for i in 0..3 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                let has_headers = req.contains("x-appid: test_id")
                    && req.contains("x-timestamp:")
                    && req.contains("x-signature:");
                let resp = if i == 2 {
                    "HTTP/1.1 403 Forbidden\r\nX-Error-Message: Invalid Signature\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                } else if !has_headers {
                    "HTTP/1.1 403 Forbidden\r\nX-Error-Message: Missing Authentication Headers\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                } else if req.contains("/api/v2/search/episodes") {
                    let body = r#"{"success":true,"animes":[{"animeTitle":"芙莉莲","episodes":[{"episodeId":100010001,"episodeTitle":"第1话"}]}]}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                } else {
                    let body = r#"{"comments":[{"p":"3.0,1,16777215,u","m":"签名弹幕OK"}]}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                };
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let signed = DanmakuClient::with_options(
            Some(DandanAuth::new("test_id", "test_secret")),
            None,
        );
        let pool = signed
            .fetch_dandan_compatible_query(
                &format!("http://{addr}"),
                &DanmakuQuery {
                    keyword: "芙莉莲".into(),
                    season_num: Some(1),
                    episode_num: Some(1),
                },
                "弹弹play",
                true,
            )
            .await
            .expect("signed mock should succeed");
        assert_eq!(pool.comments.len(), 1);
        assert_eq!(pool.comments[0].text, "签名弹幕OK");

        let auth_err = signed
            .fetch_dandan_compatible_query(
                &format!("http://{addr}"),
                &DanmakuQuery {
                    keyword: "芙莉莲".into(),
                    season_num: Some(1),
                    episode_num: Some(1),
                },
                "弹弹play",
                true,
            )
            .await
            .unwrap_err();
        match auth_err {
            DanmakuError::AuthFailed(msg) => assert!(msg.contains("Invalid Signature")),
            other => panic!("expected AuthFailed, got {other:?}"),
        }
    }
}
