use serde::Deserialize;
use thiserror::Error;

use crate::model::{DanmakuComment, DanmakuMode};

#[derive(Debug, Error)]
pub enum DanmakuError {
    #[error("弹弹play 官方接口需配置 AppId 与 AppSecret（请在「设置 → 播放 → 弹幕」填写，或改用自定义 danmu_api）")]
    AuthRequired,
    #[error("弹弹play 认证失败: {0}")]
    AuthFailed(String),
    #[error("弹幕接口返回错误 (HTTP {status}): {message}")]
    ApiStatus { status: u16, message: String },
    #[error("弹幕网络请求失败: {0}")]
    Http(#[from] reqwest::Error),
    #[error("弹幕 JSON 解析失败: {0}")]
    Json(String),
    #[error("弹幕接口未匹配到对应剧集")]
    NotFound,
}

/// 反转义常见 XML 实体（含十进制/十六进制数字实体）
fn unescape_xml_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let entity = &after[..semi];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                s if s.starts_with("#x") || s.starts_with("#X") => {
                    u32::from_str_radix(&s[2..], 16).ok().and_then(char::from_u32)
                }
                s if s.starts_with('#') => s[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn map_mode_num(mode: u32) -> DanmakuMode {
    match mode {
        4 => DanmakuMode::Bottom,
        5 => DanmakuMode::Top,
        _ => DanmakuMode::Scroll,
    }
}

/// 解析 B 站 / 兼容 XML 弹幕文件：`<d p="time,mode,size,color,...">text</d>`
pub fn parse_bilibili_xml(xml: &str) -> Vec<DanmakuComment> {
    let mut comments = Vec::new();
    let mut cursor = xml;
    while let Some(start_idx) = cursor.find("<d ") {
        let after_d = &cursor[start_idx + 3..];
        let Some(tag_end) = after_d.find('>') else {
            break;
        };
        let attrs = &after_d[..tag_end];
        let body_start = &after_d[tag_end + 1..];
        let Some(close_idx) = body_start.find("</d>") else {
            break;
        };
        let raw_text = &body_start[..close_idx];
        cursor = &body_start[close_idx + 4..];

        // 提取 p="..." 属性（兼容单双引号）
        let p_val = attrs
            .find("p=\"")
            .and_then(|i| {
                let s = &attrs[i + 3..];
                s.find('"').map(|e| &s[..e])
            })
            .or_else(|| {
                attrs.find("p='").and_then(|i| {
                    let s = &attrs[i + 3..];
                    s.find('\'').map(|e| &s[..e])
                })
            });

        let Some(p_attr) = p_val else {
            continue;
        };
        let mut fields = p_attr.split(',');
        let Some(time_sec) = fields.next().and_then(|v| v.trim().parse::<f64>().ok()) else {
            continue;
        };
        let mode_num = fields
            .next()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(1);
        let _size = fields.next();
        let color_rgb = fields
            .next()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(0xFF_FF_FF)
            & 0xFF_FF_FF;

        let text = unescape_xml_entities(raw_text).trim().to_string();
        if text.is_empty() || !time_sec.is_finite() || time_sec < 0.0 {
            continue;
        }
        comments.push(DanmakuComment {
            time_sec,
            mode: map_mode_num(mode_num),
            color_rgb,
            text,
            source: "XML".to_string(),
        });
    }
    comments.sort_by(|a, b| a.time_sec.total_cmp(&b.time_sec));
    comments
}

#[derive(Debug, Deserialize)]
struct DandanResponse {
    #[serde(default)]
    comments: Vec<DandanCommentDto>,
}

#[derive(Debug, Deserialize)]
struct DandanCommentDto {
    #[serde(default)]
    p: String,
    #[serde(default)]
    m: String,
}

/// 解析弹弹play / `danmu_api` JSON：`{"comments":[{"p":"time,mode,color,uid","m":"text"}]}`
pub fn parse_dandanplay_json(json: &str) -> Result<Vec<DanmakuComment>, DanmakuError> {
    let resp: DandanResponse =
        serde_json::from_str(json).map_err(|e| DanmakuError::Json(e.to_string()))?;
    let mut out = Vec::with_capacity(resp.comments.len());
    for c in resp.comments {
        let mut parts = c.p.split(',');
        let Some(time_sec) = parts.next().and_then(|v| v.trim().parse::<f64>().ok()) else {
            continue;
        };
        let mode_num = parts
            .next()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(1);
        let color_rgb = parts
            .next()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(0xFF_FF_FF)
            & 0xFF_FF_FF;
        let text = c.m.trim().to_string();
        if text.is_empty() || !time_sec.is_finite() || time_sec < 0.0 {
            continue;
        }
        out.push(DanmakuComment {
            time_sec,
            mode: map_mode_num(mode_num),
            color_rgb,
            text,
            source: "DandanPlay".to_string(),
        });
    }
    out.sort_by(|a, b| a.time_sec.total_cmp(&b.time_sec));
    Ok(out)
}
