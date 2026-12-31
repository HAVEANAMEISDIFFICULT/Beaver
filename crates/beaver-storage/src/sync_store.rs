use beaver_win32::{dpapi_protect, dpapi_unprotect};
use chrono::Utc;
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::db::{Database, StorageError};

const WEBDAV_PASS_KEY: &str = "webdav_pass_dpapi_hex";
const DANDANPLAY_SECRET_KEY: &str = "dandanplay_secret_dpapi_hex";
const MAX_OUTBOX_RETRIES: i32 = 8;

/// 第三方观影记录同步服务商
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncProviderKind {
    Trakt,
    Simkl,
    WeTrakr,
}

impl SyncProviderKind {
    pub const ALL: &'static [Self] = &[Self::Trakt, Self::Simkl, Self::WeTrakr];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Trakt => "trakt",
            Self::Simkl => "simkl",
            Self::WeTrakr => "wetrakr",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "simkl" => Self::Simkl,
            "wetrakr" => Self::WeTrakr,
            _ => Self::Trakt,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Trakt => "Trakt",
            Self::Simkl => "Simkl",
            Self::WeTrakr => "WeTrakr",
        }
    }
}

/// 同步账号凭证（序列化为 JSON 后经 Windows DPAPI 绑定当前用户加密落盘）
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncCredentials {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub custom_endpoint: Option<String>,
}

/// 已绑定的第三方同步账号记录
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncAccount {
    pub provider: SyncProviderKind,
    pub creds: SyncCredentials,
    pub auto_scrobble: bool,
    pub last_sync_at: Option<String>,
}

/// 离线同步重试队列条目
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncOutboxItem {
    pub id: i64,
    pub provider: SyncProviderKind,
    pub payload_json: String,
    pub retry_count: i32,
    pub next_retry_at: String,
}

/// 第三方同步账本、DPAPI 加密 WebDAV 密码与离线 Outbox 存储仓库
#[derive(Clone)]
pub struct SyncStore {
    db: Database,
}

impl SyncStore {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    pub fn upsert_account(
        &self,
        provider: SyncProviderKind,
        creds: &SyncCredentials,
        auto_scrobble: bool,
    ) -> Result<(), StorageError> {
        let json = serde_json::to_vec(creds)?;
        let enc = dpapi_protect(&json)?;
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO sync_accounts (provider, encrypted_oauth, auto_scrobble, last_sync_at)
                 VALUES (?1, ?2, ?3, NULL)
                 ON CONFLICT(provider) DO UPDATE SET
                    encrypted_oauth = excluded.encrypted_oauth,
                    auto_scrobble = excluded.auto_scrobble",
                params![provider.as_str(), enc, auto_scrobble as i32],
            )?;
            Ok(())
        })
    }

    pub fn list_accounts(&self) -> Result<Vec<SyncAccount>, StorageError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT provider, encrypted_oauth, auto_scrobble, last_sync_at
                 FROM sync_accounts ORDER BY provider ASC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, i32>(2)? != 0,
                    row.get::<_, Option<String>>(3)?,
                ))
            })?;
            let mut out = Vec::new();
            for row in rows {
                let (p_str, enc, auto_scrobble, last_sync_at) = row?;
                let plain = dpapi_unprotect(&enc)?;
                let creds: SyncCredentials = serde_json::from_slice(&plain)?;
                out.push(SyncAccount {
                    provider: SyncProviderKind::from_str_lossy(&p_str),
                    creds,
                    auto_scrobble,
                    last_sync_at,
                });
            }
            Ok(out)
        })
    }

    pub fn delete_account(&self, provider: SyncProviderKind) -> Result<(), StorageError> {
        self.db.with_conn(|conn| {
            conn.execute(
                "DELETE FROM sync_accounts WHERE provider = ?1",
                params![provider.as_str()],
            )?;
            Ok(())
        })
    }

    pub fn touch_last_sync(&self, provider: SyncProviderKind) -> Result<(), StorageError> {
        let now = Utc::now().to_rfc3339();
        self.db.with_conn(|conn| {
            conn.execute(
                "UPDATE sync_accounts SET last_sync_at = ?2 WHERE provider = ?1",
                params![provider.as_str(), now],
            )?;
            Ok(())
        })
    }

    pub fn enqueue_outbox(
        &self,
        provider: SyncProviderKind,
        payload_json: &str,
    ) -> Result<i64, StorageError> {
        let next = Utc::now().to_rfc3339();
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO sync_outbox (provider, payload_json, retry_count, next_retry_at)
                 VALUES (?1, ?2, 0, ?3)",
                params![provider.as_str(), payload_json, next],
            )?;
            Ok(conn.last_insert_rowid())
        })
    }

    pub fn list_due_outbox(&self, limit: usize) -> Result<Vec<SyncOutboxItem>, StorageError> {
        let now = Utc::now().to_rfc3339();
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, provider, payload_json, retry_count, next_retry_at
                 FROM sync_outbox
                 WHERE next_retry_at <= ?1
                 ORDER BY id ASC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![now, limit as i64], |row| {
                Ok(SyncOutboxItem {
                    id: row.get(0)?,
                    provider: SyncProviderKind::from_str_lossy(&row.get::<_, String>(1)?),
                    payload_json: row.get(2)?,
                    retry_count: row.get(3)?,
                    next_retry_at: row.get(4)?,
                })
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    pub fn count_outbox(&self) -> Result<usize, StorageError> {
        self.db.with_conn(|conn| {
            let cnt: i64 = conn.query_row("SELECT COUNT(*) FROM sync_outbox", [], |r| r.get(0))?;
            Ok(cnt.max(0) as usize)
        })
    }

    pub fn delete_outbox(&self, id: i64) -> Result<(), StorageError> {
        self.db.with_conn(|conn| {
            conn.execute("DELETE FROM sync_outbox WHERE id = ?1", params![id])?;
            Ok(())
        })
    }

    /// 指数退避（30s * 2^retry，封顶 3600s）；超过 8 次自动清理防死信堆积
    pub fn bump_outbox_retry(&self, id: i64, current_retry: i32) -> Result<(), StorageError> {
        let next_retry = current_retry + 1;
        if next_retry > MAX_OUTBOX_RETRIES {
            return self.delete_outbox(id);
        }
        let delay_sec = (30_i64.saturating_mul(1_i64 << current_retry.clamp(0, 7))).min(3600);
        let next_at = (Utc::now() + chrono::Duration::seconds(delay_sec)).to_rfc3339();
        self.db.with_conn(|conn| {
            conn.execute(
                "UPDATE sync_outbox SET retry_count = ?2, next_retry_at = ?3 WHERE id = ?1",
                params![id, next_retry, next_at],
            )?;
            Ok(())
        })
    }

    /// 使用 Windows DPAPI 加密保存 WebDAV 密码
    pub fn set_webdav_password(&self, password: &str) -> Result<(), StorageError> {
        let now = Utc::now().to_rfc3339();
        let hex_val = if password.is_empty() {
            String::new()
        } else {
            hex::encode(dpapi_protect(password.as_bytes())?)
        };
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO app_settings (key, value, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                params![WEBDAV_PASS_KEY, hex_val, now],
            )?;
            Ok(())
        })
    }

    /// 解密读取 WebDAV 密码
    pub fn get_webdav_password(&self) -> Result<String, StorageError> {
        self.get_dpapi_setting(WEBDAV_PASS_KEY)
    }

    /// 使用 Windows DPAPI 加密保存弹弹play 开放平台 AppSecret
    pub fn set_dandanplay_secret(&self, secret: &str) -> Result<(), StorageError> {
        self.set_dpapi_setting(DANDANPLAY_SECRET_KEY, secret)
    }

    /// 解密读取弹弹play 开放平台 AppSecret
    pub fn get_dandanplay_secret(&self) -> Result<String, StorageError> {
        self.get_dpapi_setting(DANDANPLAY_SECRET_KEY)
    }

    fn set_dpapi_setting(&self, key: &str, value: &str) -> Result<(), StorageError> {
        let now = Utc::now().to_rfc3339();
        let hex_val = if value.is_empty() {
            String::new()
        } else {
            hex::encode(dpapi_protect(value.as_bytes())?)
        };
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO app_settings (key, value, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                params![key, hex_val, now],
            )?;
            Ok(())
        })
    }

    fn get_dpapi_setting(&self, key: &str) -> Result<String, StorageError> {
        let hex_opt: Option<String> = self.db.with_conn(|conn| {
            let mut stmt = conn.prepare("SELECT value FROM app_settings WHERE key = ?1")?;
            let mut rows = stmt.query(params![key])?;
            if let Some(row) = rows.next()? {
                Ok(Some(row.get(0)?))
            } else {
                Ok(None)
            }
        })?;
        let Some(h) = hex_opt.filter(|s| !s.is_empty()) else {
            return Ok(String::new());
        };
        let bytes = hex::decode(h).map_err(|_| StorageError::LockPoisoned)?;
        let plain = dpapi_unprotect(&bytes)?;
        Ok(String::from_utf8_lossy(&plain).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_store_dpapi_accounts_and_outbox_backoff() {
        let db = Database::open_in_memory().unwrap();
        let store = SyncStore::new(db);

        let creds = SyncCredentials {
            access_token: "trakt-secret-token".into(),
            refresh_token: Some("rt-1".into()),
            api_key: Some("client-id".into()),
            custom_endpoint: None,
        };
        store
            .upsert_account(SyncProviderKind::Trakt, &creds, true)
            .unwrap();
        let accounts = store.list_accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].creds.access_token, "trakt-secret-token");
        assert!(accounts[0].auto_scrobble);

        store.touch_last_sync(SyncProviderKind::Trakt).unwrap();
        assert!(store.list_accounts().unwrap()[0].last_sync_at.is_some());

        let oid = store
            .enqueue_outbox(SyncProviderKind::Trakt, r#"{"action":"stop"}"#)
            .unwrap();
        assert_eq!(store.count_outbox().unwrap(), 1);
        let due = store.list_due_outbox(10).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, oid);

        // 触发指数退避后，该条目暂不到期
        store.bump_outbox_retry(oid, 0).unwrap();
        assert!(store.list_due_outbox(10).unwrap().is_empty());

        // 超过最大重试次数自动清理防死信
        store.bump_outbox_retry(oid, MAX_OUTBOX_RETRIES).unwrap();
        assert_eq!(store.count_outbox().unwrap(), 0);

        store.set_webdav_password("dav-pass-!@#").unwrap();
        assert_eq!(store.get_webdav_password().unwrap(), "dav-pass-!@#");

        store.set_dandanplay_secret("ddp-secret-xyz").unwrap();
        assert_eq!(store.get_dandanplay_secret().unwrap(), "ddp-secret-xyz");
    }
}
