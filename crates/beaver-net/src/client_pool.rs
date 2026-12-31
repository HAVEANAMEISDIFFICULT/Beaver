use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use beaver_core::{ProxyMode, RequestIdentity, ServerConfig};
use beaver_win32::detect_windows_system_proxy;
use reqwest::{Client, Proxy, redirect::Policy};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum NetError {
    #[error("HTTP 客户端构建或请求失败: {0}")]
    Http(#[from] reqwest::Error),
    #[error("无效代理地址 '{0}': {1}")]
    InvalidProxy(String, String),
    #[error("无效 URL: {0}")]
    InvalidUrl(#[from] url::ParseError),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ClientCacheKey {
    identity: RequestIdentity,
    proxy_mode: ProxyMode,
    proxy_url: Option<String>,
    follow_redirects: bool,
}

/// 按 `(RequestIdentity, ProxyMode, proxy_url, redirect)` 缓存复用的 `reqwest::Client` 连接池
#[derive(Clone)]
pub struct HttpClientPool {
    identity: Arc<AtomicU8>,
    cache: Arc<RwLock<HashMap<ClientCacheKey, Client>>>,
}

impl Default for HttpClientPool {
    fn default() -> Self {
        Self {
            identity: Arc::new(AtomicU8::new(RequestIdentity::default().to_u8())),
            cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}

impl HttpClientPool {
    pub fn new() -> Self {
        Self::default()
    }

    /// 读取当前全局请求身份
    pub fn request_identity(&self) -> RequestIdentity {
        RequestIdentity::from_u8(self.identity.load(Ordering::Acquire))
    }

    /// 切换全局请求身份，并清空已缓存客户端使新 User-Agent 即时生效
    pub fn set_request_identity(&self, identity: RequestIdentity) {
        let prev = self.identity.swap(identity.to_u8(), Ordering::AcqRel);
        if prev != identity.to_u8()
            && let Ok(mut guard) = self.cache.write()
        {
            guard.clear();
        }
    }

    /// 为指定服务器获取带代理分流策略的客户端（默认自动跟随重定向）
    pub fn client_for_server(&self, server: &ServerConfig) -> Result<Client, NetError> {
        self.get_or_build(server.proxy_mode, server.custom_proxy_url.as_deref(), true)
    }

    /// 为指定服务器获取不自动跟随重定向的客户端（用于 STRM / 302 探测）
    pub fn no_redirect_client_for_server(&self, server: &ServerConfig) -> Result<Client, NetError> {
        self.get_or_build(server.proxy_mode, server.custom_proxy_url.as_deref(), false)
    }

    /// 直接按代理模式获取客户端（供图片下载与未绑定服务器请求使用）
    pub fn get_or_build(
        &self,
        proxy_mode: ProxyMode,
        custom_proxy: Option<&str>,
        follow_redirects: bool,
    ) -> Result<Client, NetError> {
        let identity = self.request_identity();
        let resolved_proxy = match proxy_mode {
            ProxyMode::Direct => None,
            ProxyMode::System => detect_windows_system_proxy(),
            ProxyMode::Custom => custom_proxy
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| {
                    if s.contains("://") {
                        s.to_string()
                    } else {
                        format!("http://{s}")
                    }
                }),
        };

        let key = ClientCacheKey {
            identity,
            proxy_mode,
            proxy_url: resolved_proxy.clone(),
            follow_redirects,
        };

        if let Ok(guard) = self.cache.read()
            && let Some(client) = guard.get(&key)
        {
            return Ok(client.clone());
        }

        let mut builder = Client::builder()
            .user_agent(identity.user_agent())
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(25));

        if !follow_redirects {
            builder = builder.redirect(Policy::none());
        }

        match (proxy_mode, resolved_proxy) {
            (ProxyMode::Direct, _) => {
                builder = builder.no_proxy();
            }
            (_, Some(proxy_url)) => {
                let proxy = Proxy::all(&proxy_url)
                    .map_err(|e| NetError::InvalidProxy(proxy_url.clone(), e.to_string()))?;
                builder = builder.no_proxy().proxy(proxy);
            }
            (_, None) => {
                builder = builder.no_proxy();
            }
        }

        let client = builder.build()?;
        if let Ok(mut guard) = self.cache.write() {
            guard.insert(key, client.clone());
        }
        Ok(client)
    }
}
