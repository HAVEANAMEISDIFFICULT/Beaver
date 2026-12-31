use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tracing::warn;
use uuid::Uuid;

#[derive(Clone)]
struct RelayTarget {
    upstream_url: String,
    headers: Vec<(String, String)>,
}

/// 仅监听 `127.0.0.1` 的轻量本地反向代理中继：
/// 为 PotPlayer 等自定义 HTTP Header 能力受限的外调播放器透明补齐认证头与 Range 透传。
#[derive(Clone)]
pub struct LocalHeaderProxy {
    port: u16,
    targets: Arc<Mutex<HashMap<String, RelayTarget>>>,
}

impl LocalHeaderProxy {
    /// 启动本地环回代理监听（随机空闲端口）
    pub async fn start() -> Result<Self, std::io::Error> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let targets: Arc<Mutex<HashMap<String, RelayTarget>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::limited(8))
            .connect_timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        let targets_bg = Arc::clone(&targets);
        tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    break;
                };
                let t = Arc::clone(&targets_bg);
                let c = client.clone();
                tokio::spawn(async move {
                    if let Err(e) = handle_client(socket, t, c).await {
                        warn!("LocalHeaderProxy 转发异常: {e}");
                    }
                });
            }
        });

        Ok(Self { port, targets })
    }

    /// 注册一个需注入自定义 Header 的上游地址，返回本地中继 URL
    pub fn register_target(&self, upstream_url: String, headers: Vec<(String, String)>) -> String {
        let token = Uuid::new_v4().to_string();
        if let Ok(mut map) = self.targets.lock() {
            map.insert(
                token.clone(),
                RelayTarget {
                    upstream_url,
                    headers,
                },
            );
        }
        format!("http://127.0.0.1:{}/relay/{token}", self.port)
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

async fn handle_client(
    mut sock: TcpStream,
    targets: Arc<Mutex<HashMap<String, RelayTarget>>>,
    client: reqwest::Client,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut buf = vec![0u8; 8192];
    let n = sock.read(&mut buf).await?;
    if n == 0 {
        return Ok(());
    }
    let req_str = String::from_utf8_lossy(&buf[..n]);
    let mut lines = req_str.split("\r\n");
    let Some(req_line) = lines.next() else {
        return Ok(());
    };
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/");

    let Some(token) = path
        .strip_prefix("/relay/")
        .map(|s| s.split('?').next().unwrap_or(s))
    else {
        sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await?;
        return Ok(());
    };

    let target = targets.lock().ok().and_then(|m| m.get(token).cloned());
    let Some(target) = target else {
        sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await?;
        return Ok(());
    };

    // 收集客户端发来的 Range / If-Range 请求头
    let mut hdrs = HeaderMap::new();
    for (k, v) in &target.headers {
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            hdrs.insert(name, val);
        }
    }
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            if kl == "range" || kl == "if-range" {
                if let (Ok(name), Ok(val)) = (
                    HeaderName::from_bytes(k.trim().as_bytes()),
                    HeaderValue::from_str(v.trim()),
                ) {
                    hdrs.insert(name, val);
                }
            }
        }
    }

    let req = if method.eq_ignore_ascii_case("HEAD") {
        client.head(&target.upstream_url)
    } else {
        client.get(&target.upstream_url)
    }
    .headers(hdrs);

    let mut resp = req.send().await?;
    let status = resp.status();
    let reason = status.canonical_reason().unwrap_or("OK");

    let mut head = format!("HTTP/1.1 {} {reason}\r\n", status.as_u16());
    for hname in [
        "content-type",
        "content-length",
        "content-range",
        "accept-ranges",
        "etag",
    ] {
        if let Some(v) = resp.headers().get(hname)
            && let Ok(vs) = v.to_str()
        {
            head.push_str(&format!("{hname}: {vs}\r\n"));
        }
    }
    head.push_str("Connection: close\r\n\r\n");
    sock.write_all(head.as_bytes()).await?;

    if !method.eq_ignore_ascii_case("HEAD") {
        while let Some(chunk) = resp.chunk().await? {
            if sock.write_all(&chunk).await.is_err() {
                break;
            }
        }
    }
    let _ = sock.shutdown().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_proxy_injects_headers_and_forwards_range() {
        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = upstream.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = upstream.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let n = s.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
            assert!(req.contains("x-emby-token: secret-123"));
            assert!(req.contains("range: bytes=0-3"));
            let resp = "HTTP/1.1 206 Partial Content\r\nContent-Type: video/x-matroska\r\nContent-Range: bytes 0-3/10\r\nAccept-Ranges: bytes\r\nContent-Length: 4\r\nConnection: close\r\n\r\nABCD";
            let _ = s.write_all(resp.as_bytes()).await;
            let _ = s.shutdown().await;
        });

        let proxy = LocalHeaderProxy::start().await.unwrap();
        let relay = proxy.register_target(
            format!("http://{up_addr}/stream.mkv"),
            vec![("X-Emby-Token".into(), "secret-123".into())],
        );

        let resp = reqwest::Client::new()
            .get(&relay)
            .header("Range", "bytes=0-3")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 206);
        assert_eq!(resp.text().await.unwrap(), "ABCD");
    }
}
