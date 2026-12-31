use std::time::{Duration, Instant};

use beaver_core::{ProviderKind, ServerConfig, ServerRoute};
use tokio::task::JoinSet;

use crate::client_pool::HttpClientPool;

/// 多线路并发延迟测速器
pub struct RouteLatencyTester;

impl RouteLatencyTester {
    fn ping_path(kind: ProviderKind) -> &'static str {
        match kind {
            ProviderKind::Emby | ProviderKind::Jellyfin => "/System/Ping",
            ProviderKind::FnOs => "/v/api/v1/sys/info",
        }
    }

    /// 并发探测指定服务器的所有线路，返回 `(route_id, Result<latency_ms, error_msg>)`
    pub async fn test_routes(
        pool: &HttpClientPool,
        server: &ServerConfig,
        routes: &[ServerRoute],
    ) -> Vec<(String, Result<u32, String>)> {
        let client = match pool.client_for_server(server) {
            Ok(c) => c,
            Err(e) => {
                return routes
                    .iter()
                    .map(|r| (r.id.clone(), Err(e.to_string())))
                    .collect();
            }
        };

        let probe_path = Self::ping_path(server.kind);
        let mut set = JoinSet::new();

        for route in routes {
            let client = client.clone();
            let route_id = route.id.clone();
            let url = format!("{}{}", ServerConfig::normalize_base_url(&route.base_url), probe_path);
            let fallback_url = ServerConfig::normalize_base_url(&route.base_url);

            set.spawn(async move {
                let start = Instant::now();
                let res = client
                    .get(&url)
                    .timeout(Duration::from_millis(3500))
                    .send()
                    .await;

                match res {
                    Ok(resp) if resp.status().is_success() || resp.status().as_u16() == 401 => {
                        let ms = start.elapsed().as_millis().min(u32::MAX as u128) as u32;
                        (route_id, Ok(ms))
                    }
                    Ok(resp) if resp.status().as_u16() == 404 => {
                        // 部分反代/fnOS 旧版不开放 sys/info，回退根路径探测存活
                        let fb_start = Instant::now();
                        match client
                            .get(&fallback_url)
                            .timeout(Duration::from_millis(3000))
                            .send()
                            .await
                        {
                            Ok(r) if r.status().as_u16() < 500 => {
                                let ms = fb_start.elapsed().as_millis().min(u32::MAX as u128) as u32;
                                (route_id, Ok(ms))
                            }
                            Ok(r) => (route_id, Err(format!("HTTP {}", r.status().as_u16()))),
                            Err(e) => (route_id, Err(e.to_string())),
                        }
                    }
                    Ok(resp) => (route_id, Err(format!("HTTP {}", resp.status().as_u16()))),
                    Err(e) => (route_id, Err(e.to_string())),
                }
            });
        }

        let mut results = Vec::with_capacity(routes.len());
        while let Some(joined) = set.join_next().await {
            if let Ok(item) = joined {
                results.push(item);
            }
        }
        results
    }
}
