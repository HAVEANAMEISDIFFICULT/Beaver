use std::time::Duration;

use beaver_storage::EncryptedBackupEnvelope;

use crate::scrobble::SyncError;

const BACKUP_FILENAME: &str = "beaver_backup.enc.json";

/// WebDAV 加密备份上传/还原客户端（兼容坚果云 / 群晖 / 飞牛 / Nextcloud）
#[derive(Clone)]
pub struct WebDavClient {
    http: reqwest::Client,
}

impl Default for WebDavClient {
    fn default() -> Self {
        Self::new()
    }
}

impl WebDavClient {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .user_agent(concat!("Beaver/", env!("CARGO_PKG_VERSION"), " (Windows)"))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { http }
    }

    pub fn resolve_backup_url(raw_url: &str) -> String {
        let trimmed = raw_url.trim().trim_end_matches('/');
        if trimmed.ends_with(".json") {
            trimmed.to_string()
        } else {
            format!("{trimmed}/{BACKUP_FILENAME}")
        }
    }

    pub async fn upload_encrypted_backup(
        &self,
        raw_url: &str,
        username: &str,
        password: &str,
        envelope: &EncryptedBackupEnvelope,
    ) -> Result<String, SyncError> {
        let url = Self::resolve_backup_url(raw_url);
        let body = serde_json::to_vec_pretty(envelope)?;
        let mut req = self
            .http
            .put(&url)
            .header("Content-Type", "application/json")
            .body(body);
        if !username.trim().is_empty() {
            req = req.basic_auth(username.trim(), Some(password));
        }
        let resp = req.send().await?;
        if resp.status().is_success() {
            Ok(url)
        } else {
            Err(SyncError::HttpStatus {
                status: resp.status().as_u16(),
                message: resp.text().await.unwrap_or_default(),
            })
        }
    }

    pub async fn download_encrypted_backup(
        &self,
        raw_url: &str,
        username: &str,
        password: &str,
    ) -> Result<EncryptedBackupEnvelope, SyncError> {
        let url = Self::resolve_backup_url(raw_url);
        let mut req = self.http.get(&url);
        if !username.trim().is_empty() {
            req = req.basic_auth(username.trim(), Some(password));
        }
        let resp = req.send().await?;
        if !resp.status().is_success() {
            return Err(SyncError::HttpStatus {
                status: resp.status().as_u16(),
                message: resp.text().await.unwrap_or_default(),
            });
        }
        let bytes = resp.bytes().await?;
        let env: EncryptedBackupEnvelope = serde_json::from_slice(&bytes)?;
        Ok(env)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beaver_core::AppSettings;
    use beaver_storage::{BackupBundle, decrypt_bundle, encrypt_bundle};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn webdav_put_and_get_encrypted_backup_roundtrip() {
        let store = Arc::new(Mutex::new(Vec::<u8>::new()));
        let store_c = Arc::clone(&store);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((mut s, _)) = listener.accept().await else {
                    break;
                };
                let mut data = Vec::new();
                let mut buf = [0u8; 4096];
                // 简易读取完整 HTTP 头 + body
                let header_end = loop {
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        break None;
                    }
                    data.extend_from_slice(&buf[..n]);
                    if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                        break Some(pos + 4);
                    }
                };
                let Some(he) = header_end else { continue };
                let head = String::from_utf8_lossy(&data[..he]).to_string();
                let content_len: usize = head
                    .lines()
                    .find_map(|l| {
                        let lower = l.to_ascii_lowercase();
                        lower
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse().ok())
                    })
                    .unwrap_or(0);
                while data.len() - he < content_len {
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    data.extend_from_slice(&buf[..n]);
                }

                if head.starts_with("PUT ") {
                    *store_c.lock().unwrap() = data[he..he + content_len].to_vec();
                    let _ = s
                        .write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                } else {
                    let body = store_c.lock().unwrap().clone();
                    let resp_head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = s.write_all(resp_head.as_bytes()).await;
                    let _ = s.write_all(&body).await;
                }
            }
        });

        let mut settings = AppSettings::default();
        settings.osd_auto_hide_sec = 5;
        let bundle = BackupBundle::new(settings, Vec::new());
        let env = encrypt_bundle(&bundle, "WebDavKey!").unwrap();

        let client = WebDavClient::new();
        let url = format!("http://{addr}/dav");
        let uploaded = client
            .upload_encrypted_backup(&url, "alice", "secret", &env)
            .await
            .unwrap();
        assert!(uploaded.ends_with("/beaver_backup.enc.json"));

        let downloaded = client
            .download_encrypted_backup(&url, "alice", "secret")
            .await
            .unwrap();
        let restored = decrypt_bundle(&downloaded, "WebDavKey!").unwrap();
        assert_eq!(restored.settings.osd_auto_hide_sec, 5);
    }
}
