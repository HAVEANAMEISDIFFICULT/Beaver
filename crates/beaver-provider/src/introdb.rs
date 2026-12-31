//! TheIntroDB / IntroDB 在线片头片尾标记补全客户端（静默容错，绝不阻塞起播）。

use std::time::Duration;

use beaver_core::{SkipSegment, SkipSegmentKind};
use serde_json::Value;

/// 解析 TheIntroDB v4 `/media` JSON（`intro` / `credits` 数组，毫秒时间戳）
pub fn parse_theintrodb_json(val: &Value) -> Vec<SkipSegment> {
    let mut out = Vec::new();
    let push_arr = |out: &mut Vec<SkipSegment>, key: &str, kind: SkipSegmentKind| {
        let Some(arr) = val.get(key).and_then(Value::as_array) else {
            return;
        };
        for item in arr {
            let start_ms = item.get("start_ms").and_then(Value::as_f64);
            let end_ms = item.get("end_ms").and_then(Value::as_f64);
            if let (Some(s), Some(e)) = (start_ms, end_ms)
                && e > s + 500.0
            {
                out.push(SkipSegment {
                    kind,
                    start_sec: s / 1000.0,
                    end_sec: e / 1000.0,
                });
            }
        }
    };
    push_arr(&mut out, "intro", SkipSegmentKind::Intro);
    push_arr(&mut out, "credits", SkipSegmentKind::Outro);
    out
}

/// 解析 IntroDB (`api.introdb.app/segments`) JSON（`intro` / `outro` / `credits` 对象，秒级时间戳）
pub fn parse_introdb_app_json(val: &Value) -> Vec<SkipSegment> {
    let mut out = Vec::new();
    let push_obj = |out: &mut Vec<SkipSegment>, key: &str, kind: SkipSegmentKind| {
        let Some(obj) = val.get(key).and_then(Value::as_object) else {
            return;
        };
        let start_sec = obj.get("start_sec").and_then(Value::as_f64);
        let end_sec = obj.get("end_sec").and_then(Value::as_f64);
        if let (Some(s), Some(e)) = (start_sec, end_sec)
            && e > s + 0.5
        {
            out.push(SkipSegment {
                kind,
                start_sec: s,
                end_sec: e,
            });
        }
    };
    push_obj(&mut out, "intro", SkipSegmentKind::Intro);
    push_obj(&mut out, "outro", SkipSegmentKind::Outro);
    push_obj(&mut out, "credits", SkipSegmentKind::Outro);
    out
}

/// 并发查询失败或超时时静默返回空列表，优先 TheIntroDB v4，未命中且存在 IMDb ID 时回退 IntroDB
pub async fn fetch_introdb_segments(
    client: &reqwest::Client,
    tmdb_id: Option<&str>,
    imdb_id: Option<&str>,
    season: Option<i32>,
    episode: Option<i32>,
) -> Vec<SkipSegment> {
    let tmdb = tmdb_id.map(str::trim).filter(|s| !s.is_empty());
    let imdb = imdb_id.map(str::trim).filter(|s| !s.is_empty());
    if tmdb.is_none() && imdb.is_none() {
        return Vec::new();
    }

    // 1. 尝试 TheIntroDB v4
    let mut params: Vec<(&str, String)> = Vec::new();
    if let Some(id) = imdb {
        params.push(("imdb_id", id.to_string()));
    } else if let Some(id) = tmdb {
        params.push(("tmdb_id", id.to_string()));
    }
    if let Some(s) = season {
        params.push(("season", s.to_string()));
    }
    if let Some(e) = episode {
        params.push(("episode", e.to_string()));
    }
    if let Ok(url) = reqwest::Url::parse_with_params("https://api.theintrodb.org/v4/media", &params)
        && let Ok(resp) = client
            .get(url)
            .timeout(Duration::from_secs(4))
            .send()
            .await
        && resp.status().is_success()
        && let Ok(val) = resp.json::<Value>().await
    {
        let segs = parse_theintrodb_json(&val);
        if !segs.is_empty() {
            return segs;
        }
    }

    // 2. 回退 IntroDB（仅支持 IMDb + 季/集）
    if let (Some(id), Some(s), Some(e)) = (imdb, season, episode)
        && let Ok(url) = reqwest::Url::parse_with_params(
            "https://api.introdb.app/segments",
            &[
                ("imdb_id", id.to_string()),
                ("season", s.to_string()),
                ("episode", e.to_string()),
            ],
        )
        && let Ok(resp) = client
            .get(url)
            .timeout(Duration::from_secs(4))
            .send()
            .await
        && resp.status().is_success()
        && let Ok(val) = resp.json::<Value>().await
    {
        return parse_introdb_app_json(&val);
    }

    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_theintrodb_v4_segments() {
        let val = json!({
            "intro": [{ "start_ms": 2500, "end_ms": 58000 }],
            "credits": [{ "start_ms": 1350000, "end_ms": 1440000 }]
        });
        let segs = parse_theintrodb_json(&val);
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].kind, SkipSegmentKind::Intro);
        assert!((segs[0].start_sec - 2.5).abs() < 1e-6);
        assert!((segs[0].end_sec - 58.0).abs() < 1e-6);
        assert_eq!(segs[1].kind, SkipSegmentKind::Outro);
        assert!((segs[1].start_sec - 1350.0).abs() < 1e-6);
    }

    #[test]
    fn parses_introdb_app_segments() {
        let val = json!({
            "intro": { "start_sec": 5.0, "end_sec": 92.5 },
            "outro": { "start_sec": 1320.0, "end_sec": 1410.0 }
        });
        let segs = parse_introdb_app_json(&val);
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].kind, SkipSegmentKind::Intro);
        assert!((segs[0].end_sec - 92.5).abs() < 1e-6);
        assert_eq!(segs[1].kind, SkipSegmentKind::Outro);
    }
}
