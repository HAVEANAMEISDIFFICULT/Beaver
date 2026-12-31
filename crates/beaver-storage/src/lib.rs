//! Beaver 本地持久化层：SQLite (WAL) + DPAPI 凭证加密 + 图片磁盘 LRU 缓存。

pub mod backup;
pub mod data_cache;
pub mod db;
pub mod history;
pub mod image_cache;
pub mod migrations;
pub mod servers;
pub mod settings;
pub mod sync_store;

pub use backup::{
    BackupBundle, BackupError, EncryptedBackupEnvelope, decrypt_bundle, encrypt_bundle,
    hmac_sha256,
};
pub use data_cache::{DataDiskCache, default_data_cache_dir};
pub use db::{Database, StorageError, default_app_data_dir, default_db_path};
pub use history::{HistoryStore, LocalPlayHistory};
pub use image_cache::{ImageDiskCache, default_image_cache_dir};
pub use servers::ServerStore;
pub use settings::SettingsStore;
pub use sync_store::{SyncAccount, SyncCredentials, SyncOutboxItem, SyncProviderKind, SyncStore};
