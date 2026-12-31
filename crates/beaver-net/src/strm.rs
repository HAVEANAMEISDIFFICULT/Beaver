use std::time::Duration;

use reqwest::Client;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, LOCATION};
use url::Url;

use crate::client_pool::NetError;

/// STRM / 302 重定向解析结果
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedStream {
    pub final_url: String,
    pub http_headers: Vec<(String, String)>,
    pub redirected: bool,
    pub cross_origin: bool,
}

/// 解析 STRM 或 Emby302 反代流地址（最多跟踪 5 跳重定向）
pub struct StrmResolver;

impl StrmResolver {
    pub async fn resolve_stream_url(
        no_redirect_client: &Client,
        initial_url: &str,
        initial_headers: &[(String, String)],
    ) -> Result<ResolvedStream, NetError> {
        Self::resolve_stream_url_with_policy(no_redirect_client, initial_url, initial_headers, true)
            .await
    }

    pub async fn resolve_stream_url_with_policy(
        no_redirect_client: &Client,
        initial_url: &str,
        initial_headers: &[(String, String)],
        strip_cross_origin_token: bool,
    ) -> Result<ResolvedStream, NetError> {
        let origin = Url::parse(initial_url)?;
        let initial_host = origin.host_str().map(str::to_ascii_lowercase);
        let mut current_url = origin;
        let mut redirected = false;
        let mut cross_origin = false;

        let req_headers = build_header_map(initial_headers);

        for _ in 0..5 {
            let mut head_req = no_redirect_client
                .head(current_url.as_str())
                .timeout(Duration::from_secs(5));
            if !cross_origin {
                head_req = head_req.headers(req_headers.clone());
            }

            let resp = match head_req.send().await {
                Ok(r) if r.status().is_redirection() || r.status().is_success() => r,
                _ => {
                    // 部分网盘或 Emby 反代拒绝 HEAD（400/404/405/501），降级用 Range: bytes=0-0 GET 探测 302
                    let mut get_req = no_redirect_client
                        .get(current_url.as_str())
                        .header("Range", "bytes=0-0")
                        .timeout(Duration::from_secs(5));
                    if !cross_origin {
                        get_req = get_req.headers(req_headers.clone());
                    }
                    match get_req.send().await {
                        Ok(r) => r,
                        Err(_) => break,
                    }
                }
            };

            let status = resp.status();
            if status.is_redirection()
                && let Some(loc) = resp.headers().get(LOCATION).and_then(|v| v.to_str().ok())
            {
                let next = current_url.join(loc)?;
                let next_host = next.host_str().map(str::to_ascii_lowercase);
                if next_host != initial_host {
                    cross_origin = true;
                }
                redirected = true;
                current_url = next;
                continue;
            }
            break;
        }

        // 若发生跨域跳转（如 Emby -> 阿里云盘/115 直链），按策略剥离敏感鉴权头，仅保留 User-Agent 等安全头
        let final_headers = if cross_origin && strip_cross_origin_token {
            initial_headers
                .iter()
                .filter(|(k, _)| {
                    let lower = k.to_ascii_lowercase();
                    lower == "user-agent" || lower == "referer"
                })
                .cloned()
                .collect()
        } else {
            initial_headers.to_vec()
        };

        Ok(ResolvedStream {
            final_url: current_url.to_string(),
            http_headers: final_headers,
            redirected,
            cross_origin,
        })
    }
}

fn build_header_map(headers: &[(String, String)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (k, v) in headers {
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            map.insert(name, val);
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_pool::HttpClientPool;
    use crate::latency::RouteLatencyTester;
    use beaver_core::{ProviderKind, ProxyMode, ServerConfig, ServerRoute};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_mini_server(response: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                if let Ok((mut sock, _)) = listener.accept().await {
                    let mut buf = [0u8; 1024];
                    let _ = sock.read(&mut buf).await;
                    let _ = sock.write_all(response.as_bytes()).await;
                    let _ = sock.shutdown().await;
                }
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn proxy_pool_builds_direct_and_custom_clients() {
        let pool = HttpClientPool::new();
        assert!(pool.get_or_build(ProxyMode::Direct, None, true).is_ok());
        assert!(pool.get_or_build(ProxyMode::System, None, true).is_ok());
        assert!(
            pool.get_or_build(ProxyMode::Custom, Some("http://127.0.0.1:7897"), true)
                .is_ok()
        );
    }

    #[tokio::test]
    async fn latency_tester_measures_ok_and_error_routes() {
        let ok_url = spawn_mini_server("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nEmbyServer").await;
        let bad_url = spawn_mini_server("HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n").await;

        let server = ServerConfig {
            id: "s1".into(),
            name: "test".into(),
            kind: ProviderKind::Emby,
            user_id: String::new(),
            username: String::new(),
            access_token: String::new(),
            proxy_mode: ProxyMode::Direct,
            custom_proxy_url: None,
            sort_order: 0,
            enabled: true,
            routes: vec![
                ServerRoute {
                    id: "ok".into(),
                    server_id: "s1".into(),
                    label: "ok".into(),
                    base_url: ok_url,
                    priority: 0,
                    last_latency_ms: None,
                    is_active: true,
                },
                ServerRoute {
                    id: "bad".into(),
                    server_id: "s1".into(),
                    label: "bad".into(),
                    base_url: bad_url,
                    priority: 1,
                    last_latency_ms: None,
                    is_active: false,
                },
            ],
        };

        let pool = HttpClientPool::new();
        let results = RouteLatencyTester::test_routes(&pool, &server, &server.routes).await;
        let ok_res = results.iter().find(|(id, _)| id == "ok").unwrap();
        let bad_res = results.iter().find(|(id, _)| id == "bad").unwrap();
        assert!(ok_res.1.is_ok(), "ok route should succeed: {ok_res:?}");
        assert!(bad_res.1.is_err(), "502 route should fail: {bad_res:?}");
    }

    #[tokio::test]
    async fn strm_resolver_follows_302_and_strips_token_cross_origin() {
        let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_addr = target_listener.local_addr().unwrap();
        // 使用 localhost 作为不同 host 字符串以触发跨域 Header 剥离检查
        let target_url = format!("http://localhost:{}/video.mkv", target_addr.port());
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = target_listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let _ = sock
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                    .await;
            }
        });

        let redirect_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let redirect_addr = redirect_listener.local_addr().unwrap();
        let loc_header = target_url.clone();
        tokio::spawn(async move {
            loop {
                if let Ok((mut sock, _)) = redirect_listener.accept().await {
                    let mut buf = [0u8; 1024];
                    let _ = sock.read(&mut buf).await;
                    let resp = format!(
                        "HTTP/1.1 302 Found\r\nLocation: {loc_header}\r\nContent-Length: 0\r\n\r\n"
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                } else {
                    break;
                }
            }
        });

        let pool = HttpClientPool::new();
        let client = pool.get_or_build(ProxyMode::Direct, None, false).unwrap();
        let headers = vec![
            ("X-Emby-Token".into(), "secret-123".into()),
            ("User-Agent".into(), "Beaver/0.1".into()),
        ];

        let resolved = StrmResolver::resolve_stream_url(
            &client,
            &format!("http://127.0.0.1:{}/stream", redirect_addr.port()),
            &headers,
        )
        .await
        .unwrap();

        assert!(resolved.redirected);
        assert!(resolved.cross_origin);
        assert_eq!(resolved.final_url, target_url);
        assert!(
            resolved
                .http_headers
                .iter()
                .all(|(k, _)| k.to_ascii_lowercase() != "x-emby-token")
        );
        assert!(
            resolved
                .http_headers
                .iter()
                .any(|(k, _)| k.to_ascii_lowercase() == "user-agent")
        );

        let kept = StrmResolver::resolve_stream_url_with_policy(
            &client,
            &format!("http://127.0.0.1:{}/stream", redirect_addr.port()),
            &headers,
            false,
        )
        .await
        .unwrap();
        assert!(kept.redirected && kept.cross_origin);
        assert!(
            kept.http_headers
                .iter()
                .any(|(k, _)| k.to_ascii_lowercase() == "x-emby-token")
        );
    }
}
