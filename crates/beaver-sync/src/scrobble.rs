use std::time::Duration;

use beaver_core::MediaKind;
use beaver_storage::{SyncAccount, SyncProviderKind, SyncStore};
use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;
use tracing::warn;

#[derive(Debug, Error)]
pub enum SyncError {
    #[error("网络请求失败: {0}")]
    Http(#[from] reqwest::Error),
    #[error("服务端返回错误 HTTP {status}: {message}")]
    HttpStatus { status: u16, message: String },
    #[error("存储层错误: {0}")]
    Storage(#[from] beaver_storage::StorageError),
    #[error("序列化错误: {0}")]
    Json(#[from] serde_json::Error),
}

/// 统一 Scrobble 动作
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrobbleAction {
    Start,
    Pause,
    Stop,
}

impl ScrobbleAction {
    fn as_path_segment(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Pause => "pause",
            Self::Stop => "stop",
        }
    }
}

/// 标准化观影进度同步事件
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScrobbleEvent {
    pub title: String,
    pub kind: MediaKind,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub tmdb_id: Option<String>,
    #[serde(default)]
    pub imdb_id: Option<String>,
    #[serde(default)]
    pub season: Option<i32>,
    #[serde(default)]
    pub episode: Option<i32>,
    pub progress_pct: f64,
    pub action: ScrobbleAction,
}

/// 统一第三方同步服务（支持 Trakt / Simkl / WeTrakr + 离线指数退避 Outbox）
#[derive(Clone)]
pub struct SyncService {
    store: SyncStore,
    http: reqwest::Client,
}

impl SyncService {
    pub fn new(store: SyncStore) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent(concat!("Beaver/", env!("CARGO_PKG_VERSION"), " (Windows)"))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { store, http }
    }

    pub fn store(&self) -> &SyncStore {
        &self.store
    }

    /// 向所有开启 `auto_scrobble` 的账号投递事件；失败时自动入队 `sync_outbox`
    pub async fn scrobble_all(&self, event: &ScrobbleEvent, threshold_pct: u8) -> (usize, usize) {
        let Ok(accounts) = self.store.list_accounts() else {
            return (0, 0);
        };
        let mut ok_count = 0usize;
        let mut queued_count = 0usize;

        let mut normalized = event.clone();
        normalized.progress_pct = normalized.progress_pct.clamp(0.0, 100.0);
        if normalized.action == ScrobbleAction::Stop
            && normalized.progress_pct >= (threshold_pct.clamp(50, 100) as f64)
        {
            normalized.progress_pct = normalized.progress_pct.max(threshold_pct as f64);
        }

        for acc in accounts.into_iter().filter(|a| a.auto_scrobble) {
            match self.send_one(&acc, &normalized).await {
                Ok(()) => {
                    let _ = self.store.touch_last_sync(acc.provider);
                    ok_count += 1;
                }
                Err(e) => {
                    warn!(
                        "同步 {} 失败，已转入离线重试队列: {e}",
                        acc.provider.display_name()
                    );
                    if let Ok(payload) = serde_json::to_string(&normalized) {
                        let _ = self.store.enqueue_outbox(acc.provider, &payload);
                        queued_count += 1;
                    }
                }
            }
        }
        (ok_count, queued_count)
    }

    /// 重试所有到期的离线 Outbox 条目
    pub async fn flush_outbox(&self) -> (usize, usize) {
        let Ok(due) = self.store.list_due_outbox(20) else {
            return (0, 0);
        };
        if due.is_empty() {
            return (0, 0);
        }
        let Ok(accounts) = self.store.list_accounts() else {
            return (0, 0);
        };
        let mut sent = 0usize;
        let mut failed = 0usize;

        for item in due {
            let Some(acc) = accounts.iter().find(|a| a.provider == item.provider) else {
                // 账号已删除，清理无效队列项
                let _ = self.store.delete_outbox(item.id);
                continue;
            };
            let Ok(ev) = serde_json::from_str::<ScrobbleEvent>(&item.payload_json) else {
                let _ = self.store.delete_outbox(item.id);
                continue;
            };
            match self.send_one(acc, &ev).await {
                Ok(()) => {
                    let _ = self.store.delete_outbox(item.id);
                    let _ = self.store.touch_last_sync(acc.provider);
                    sent += 1;
                }
                Err(_) => {
                    let _ = self.store.bump_outbox_retry(item.id, item.retry_count);
                    failed += 1;
                }
            }
        }
        (sent, failed)
    }

    async fn send_one(&self, acc: &SyncAccount, ev: &ScrobbleEvent) -> Result<(), SyncError> {
        match acc.provider {
            SyncProviderKind::Trakt => {
                let base = acc
                    .creds
                    .custom_endpoint
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("https://api.trakt.tv")
                    .trim_end_matches('/');
                let url = format!("{base}/scrobble/{}", ev.action.as_path_segment());
                let body = build_trakt_like_body(ev);
                let mut req = self
                    .http
                    .post(&url)
                    .header("Content-Type", "application/json")
                    .header("trakt-api-version", "2")
                    .header("Authorization", format!("Bearer {}", acc.creds.access_token))
                    .json(&body);
                if let Some(key) = acc.creds.api_key.as_deref().filter(|s| !s.trim().is_empty()) {
                    req = req.header("trakt-api-key", key);
                }
                check_status(req.send().await?).await
            }
            SyncProviderKind::Simkl => {
                let base = acc
                    .creds
                    .custom_endpoint
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("https://api.simkl.com")
                    .trim_end_matches('/');
                let url = format!("{base}/scrobble/{}", ev.action.as_path_segment());
                let body = build_trakt_like_body(ev);
                let mut req = self
                    .http
                    .post(&url)
                    .header("Content-Type", "application/json")
                    .header("Authorization", format!("Bearer {}", acc.creds.access_token))
                    .json(&body);
                if let Some(key) = acc.creds.api_key.as_deref().filter(|s| !s.trim().is_empty()) {
                    req = req.header("simkl-api-key", key);
                }
                check_status(req.send().await?).await
            }
            SyncProviderKind::WeTrakr => {
                let base = acc
                    .creds
                    .custom_endpoint
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("https://api.wetrakr.com")
                    .trim_end_matches('/');
                let url = format!("{base}/api/v1/scrobble");
                let body = json!({
                    "action": ev.action.as_path_segment(),
                    "title": ev.title,
                    "kind": if ev.kind == MediaKind::Episode || ev.kind == MediaKind::Series { "episode" } else { "movie" },
                    "tmdb_id": ev.tmdb_id,
                    "imdb_id": ev.imdb_id,
                    "season": ev.season,
                    "episode": ev.episode,
                    "progress": ev.progress_pct,
                });
                let resp = self
                    .http
                    .post(&url)
                    .header("Authorization", format!("Bearer {}", acc.creds.access_token))
                    .json(&body)
                    .send()
                    .await?;
                check_status(resp).await
            }
        }
    }
}

fn build_trakt_like_body(ev: &ScrobbleEvent) -> serde_json::Value {
    let ids = json!({
        "tmdb": ev.tmdb_id.as_deref().and_then(|s| s.parse::<u64>().ok()),
        "imdb": ev.imdb_id,
    });
    if ev.kind == MediaKind::Episode || ev.kind == MediaKind::Series {
        json!({
            "show": { "title": ev.title, "year": ev.year, "ids": ids },
            "episode": { "season": ev.season.unwrap_or(1), "number": ev.episode.unwrap_or(1) },
            "progress": ev.progress_pct,
        })
    } else {
        json!({
            "movie": { "title": ev.title, "year": ev.year, "ids": ids },
            "progress": ev.progress_pct,
        })
    }
}

async fn check_status(resp: reqwest::Response) -> Result<(), SyncError> {
    let status = resp.status();
    if status.is_success() {
        return Ok(());
    }
    let message = resp.text().await.unwrap_or_default();
    Err(SyncError::HttpStatus {
        status: status.as_u16(),
        message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use beaver_storage::{Database, SyncCredentials};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn scrobble_queues_on_failure_and_flushes_when_recovered() {
        let fail_flag = Arc::new(Mutex::new(true));
        let seen_paths = Arc::new(Mutex::new(Vec::<String>::new()));
        let fail_c = Arc::clone(&fail_flag);
        let seen_c = Arc::clone(&seen_paths);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("").to_string();
                seen_c.lock().unwrap().push(first_line);
                let should_fail = *fail_c.lock().unwrap();
                let resp = if should_fail {
                    "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
                };
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let db = Database::open_in_memory().unwrap();
        let store = SyncStore::new(db);
        let endpoint = format!("http://{addr}");
        store
            .upsert_account(
                SyncProviderKind::Trakt,
                &SyncCredentials {
                    access_token: "tok-trakt".into(),
                    refresh_token: None,
                    api_key: Some("cid".into()),
                    custom_endpoint: Some(endpoint.clone()),
                },
                true,
            )
            .unwrap();
        store
            .upsert_account(
                SyncProviderKind::WeTrakr,
                &SyncCredentials {
                    access_token: "tok-we".into(),
                    refresh_token: None,
                    api_key: None,
                    custom_endpoint: Some(endpoint),
                },
                true,
            )
            .unwrap();

        let svc = SyncService::new(store.clone());
        let ev = ScrobbleEvent {
            title: "葬送的芙莉莲".into(),
            kind: MediaKind::Episode,
            year: Some(2023),
            tmdb_id: Some("209867".into()),
            imdb_id: None,
            season: Some(1),
            episode: Some(1),
            progress_pct: 90.0,
            action: ScrobbleAction::Stop,
        };

        // 首次故障 -> 2 条全部进入离线队列
        let (ok, queued) = svc.scrobble_all(&ev, 85).await;
        assert_eq!((ok, queued), (0, 2));
        assert_eq!(store.count_outbox().unwrap(), 2);

        // 服务恢复 -> flush 清空队列
        *fail_flag.lock().unwrap() = false;
        let (sent, failed) = svc.flush_outbox().await;
        assert_eq!((sent, failed), (2, 0));
        assert_eq!(store.count_outbox().unwrap(), 0);
        assert!(seen_paths.lock().unwrap().iter().any(|l| l.contains("/scrobble/stop")));
        assert!(seen_paths.lock().unwrap().iter().any(|l| l.contains("/api/v1/scrobble")));
    }
}
