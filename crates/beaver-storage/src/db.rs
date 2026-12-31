use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::Connection;
use thiserror::Error;
use tracing::info;

use crate::migrations;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("SQLite 错误: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("I/O 错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON 错误: {0}")]
    Json(#[from] serde_json::Error),
    #[error("DPAPI 加解密错误: {0}")]
    Dpapi(#[from] beaver_win32::DpapiError),
    #[error("数据库锁已损坏")]
    LockPoisoned,
}

/// 线程安全的 SQLite 数据库句柄（开启 WAL、外键约束与版本化迁移）
#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self, StorageError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        maybe_migrate_legacy_db(path);
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(Duration::from_secs(5))?;
        migrations::run_migrations(&conn)?;
        info!("已打开 SQLite 数据库: {}", path.display());
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        migrations::run_migrations(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn with_conn<T, F>(&self, f: F) -> Result<T, StorageError>
    where
        F: FnOnce(&Connection) -> Result<T, StorageError>,
    {
        let guard = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        f(&guard)
    }

    pub fn with_conn_mut<T, F>(&self, f: F) -> Result<T, StorageError>
    where
        F: FnOnce(&mut Connection) -> Result<T, StorageError>,
    {
        let mut guard = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        f(&mut guard)
    }
}

/// 首次切换到便携目录时，若旧 `%LOCALAPPDATA%\Beaver\beaver.db` 存在则自动复制迁移，保留已有服务器与设置
fn maybe_migrate_legacy_db(target_path: &Path) {
    if target_path.exists() || target_path != beaver_core::db_path() {
        return;
    }
    let Some(legacy_dir) = beaver_core::legacy_localappdata_dir() else {
        return;
    };
    let legacy_db = legacy_dir.join("beaver.db");
    if !legacy_db.is_file() || legacy_db == target_path {
        return;
    }
    if std::fs::copy(&legacy_db, target_path).is_ok() {
        for suffix in ["-wal", "-shm"] {
            let src = legacy_dir.join(format!("beaver.db{suffix}"));
            let dst = target_path.with_file_name(format!("beaver.db{suffix}"));
            if src.is_file() {
                let _ = std::fs::copy(&src, &dst);
            }
        }
        info!(
            "已从旧目录自动迁移 SQLite 数据库: {} -> {}",
            legacy_db.display(),
            target_path.display()
        );
    }
}

/// 默认应用数据目录（优先便携目录 `<安装目录>\data`，不可写时自动回退至 `%LOCALAPPDATA%\Beaver`）
pub fn default_app_data_dir() -> PathBuf {
    beaver_core::app_data_dir()
}

/// 默认 SQLite 数据库文件路径
pub fn default_db_path() -> PathBuf {
    beaver_core::db_path()
}
