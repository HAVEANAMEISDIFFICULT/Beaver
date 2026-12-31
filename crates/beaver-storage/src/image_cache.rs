use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use crate::db::StorageError;

/// 默认海报图片磁盘缓存目录：`<便携 data>\cache\images`
pub fn default_image_cache_dir() -> PathBuf {
    beaver_core::image_cache_dir()
}

/// 递归收集目录下所有文件路径与大小、修改时间（覆盖 `trickplay\` 等子目录）
fn collect_files_recursive(
    dir: &Path,
    out: &mut Vec<(PathBuf, u64, SystemTime)>,
) -> Result<(), StorageError> {
    if !dir.exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_files_recursive(&path, out)?;
        } else if path.is_file() {
            let meta = entry.metadata()?;
            let size = meta.len();
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            out.push((path, size, modified));
        }
    }
    Ok(())
}

/// 递归清理空子目录（保留根目录本身）
fn remove_empty_subdirs(dir: &Path, is_root: bool) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            remove_empty_subdirs(&path, false);
        }
    }
    if !is_root {
        let _ = std::fs::remove_dir(dir);
    }
}

/// 基于 SHA-256 哈希、TTL 过期与修改时间 LRU 淘汰的图片磁盘缓存
#[derive(Clone)]
pub struct ImageDiskCache {
    dir: PathBuf,
}

impl ImageDiskCache {
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, StorageError> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    pub fn cache_dir(&self) -> &Path {
        &self.dir
    }

    pub fn path_for_url(&self, url: &str) -> PathBuf {
        let mut hasher = Sha256::new();
        hasher.update(url.as_bytes());
        let key = hex::encode(hasher.finalize());
        self.dir.join(format!("{key}.img"))
    }

    pub fn get_cached_path(&self, url: &str) -> Option<PathBuf> {
        let path = self.path_for_url(url);
        if path.is_file() { Some(path) } else { None }
    }

    /// 按 TTL 天数读取缓存路径（`max_age_days == 0` 表示永不过期）；过期时自动删除并返回 `None`
    pub fn get_cached_path_with_ttl(&self, url: &str, max_age_days: u32) -> Option<PathBuf> {
        let path = self.path_for_url(url);
        if !path.is_file() {
            return None;
        }
        if max_age_days > 0
            && let Ok(meta) = std::fs::metadata(&path)
            && let Ok(modified) = meta.modified()
        {
            let max_age = Duration::from_secs(u64::from(max_age_days).saturating_mul(86_400));
            let age = SystemTime::now()
                .duration_since(modified)
                .unwrap_or(Duration::ZERO);
            if age > max_age {
                let _ = std::fs::remove_file(&path);
                return None;
            }
        }
        Some(path)
    }

    pub fn put_bytes(&self, url: &str, bytes: &[u8]) -> Result<PathBuf, StorageError> {
        std::fs::create_dir_all(&self.dir)?;
        let target = self.path_for_url(url);
        let tmp = target.with_extension("tmp");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, &target)?;
        Ok(target)
    }

    /// 按过期天数递归清理超过期限的图片缓存（`max_age_days == 0` 表示永不过期）
    pub fn prune_expired(&self, max_age_days: u32) -> Result<usize, StorageError> {
        if max_age_days == 0 {
            return Ok(0);
        }
        let max_age = Duration::from_secs(u64::from(max_age_days).saturating_mul(86_400));
        self.prune_expired_older_than(max_age)
    }

    /// 按精确时长递归清理超过 `max_age` 未更新的图片缓存文件
    pub fn prune_expired_older_than(&self, max_age: Duration) -> Result<usize, StorageError> {
        let mut entries = Vec::new();
        collect_files_recursive(&self.dir, &mut entries)?;
        let now = SystemTime::now();
        let mut removed = 0usize;
        for (path, _, modified) in entries {
            let age = now.duration_since(modified).unwrap_or(Duration::ZERO);
            if age > max_age && std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
        if removed > 0 {
            remove_empty_subdirs(&self.dir, true);
        }
        Ok(removed)
    }

    /// 按文件修改时间由旧到新删除，直到目录总占用不超过 `max_bytes`
    pub fn prune_to_budget(&self, max_bytes: u64) -> Result<usize, StorageError> {
        let mut entries = Vec::new();
        collect_files_recursive(&self.dir, &mut entries)?;
        let total_init: u64 = entries.iter().fold(0u64, |acc, (_, s, _)| acc.saturating_add(*s));
        let mut total = total_init;

        if total <= max_bytes {
            return Ok(0);
        }

        entries.sort_by_key(|(_, _, m)| *m);
        let mut removed = 0usize;
        for (path, size, _) in entries {
            if total <= max_bytes {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(size);
                removed += 1;
            }
        }
        if removed > 0 {
            remove_empty_subdirs(&self.dir, true);
        }
        Ok(removed)
    }

    /// 递归统计磁盘缓存目录下的文件数与总字节数（包含 `trickplay\` 等子目录）
    pub fn total_size_bytes(&self) -> Result<(usize, u64), StorageError> {
        let mut entries = Vec::new();
        collect_files_recursive(&self.dir, &mut entries)?;
        let count = entries.len();
        let total = entries.iter().fold(0u64, |acc, (_, s, _)| acc.saturating_add(*s));
        Ok((count, total))
    }

    /// 递归清空磁盘缓存目录下所有缓存文件与子目录（保留根目录），并返回删除文件数
    pub fn clear_all(&self) -> Result<usize, StorageError> {
        let mut entries = Vec::new();
        collect_files_recursive(&self.dir, &mut entries)?;
        let mut removed = 0usize;
        for (path, _, _) in entries {
            if std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
        remove_empty_subdirs(&self.dir, true);
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::history::HistoryStore;
    use crate::servers::ServerStore;
    use crate::settings::SettingsStore;
    use beaver_core::{ProviderKind, ProxyMode, ServerConfig, ServerRoute};
    use uuid::Uuid;

    #[test]
    fn migrations_are_idempotent_and_server_store_encrypts_token() {
        let db = Database::open_in_memory().expect("open mem db");
        let store = ServerStore::new(db.clone());
        let secret_token = "super_secret_emby_token_中文!";

        let server = ServerConfig {
            id: "srv-1".into(),
            name: "家里 NAS".into(),
            kind: ProviderKind::Emby,
            user_id: "uid-1".into(),
            username: "admin".into(),
            access_token: secret_token.into(),
            proxy_mode: ProxyMode::Custom,
            custom_proxy_url: Some("http://127.0.0.1:7897".into()),
            sort_order: 0,
            enabled: true,
            routes: vec![
                ServerRoute {
                    id: "rt-1".into(),
                    server_id: "srv-1".into(),
                    label: "内网直连".into(),
                    base_url: "http://192.168.1.10:8096/".into(),
                    priority: 0,
                    last_latency_ms: Some(4),
                    is_active: true,
                },
                ServerRoute {
                    id: "rt-2".into(),
                    server_id: "srv-1".into(),
                    label: "公网反代".into(),
                    base_url: "https://emby.example.com".into(),
                    priority: 1,
                    last_latency_ms: None,
                    is_active: false,
                },
            ],
        };

        store.upsert_server(&server).expect("upsert server");

        // 确认数据库底层密文不等于明文
        let raw = store.raw_encrypted_token("srv-1").unwrap().unwrap();
        assert_ne!(raw, secret_token.as_bytes());

        // 读出自动解密且 base_url 末尾斜杠已归一化
        let loaded = store.get_server("srv-1").unwrap().unwrap();
        assert_eq!(loaded.access_token, secret_token);
        assert_eq!(loaded.routes.len(), 2);
        assert_eq!(loaded.routes[0].base_url, "http://192.168.1.10:8096");

        // 切换活动线路与更新延迟
        store.set_active_route("srv-1", "rt-2").unwrap();
        store.update_route_latency("rt-2", Some(38)).unwrap();
        let updated = store.get_server("srv-1").unwrap().unwrap();
        assert_eq!(updated.active_route().unwrap().id, "rt-2");
        assert_eq!(updated.active_route().unwrap().last_latency_ms, Some(38));

        // 停用/启用与在线更新代理策略
        store.set_server_enabled("srv-1", false).unwrap();
        assert!(!store.get_server("srv-1").unwrap().unwrap().enabled);
        store.set_server_enabled("srv-1", true).unwrap();
        assert!(store.get_server("srv-1").unwrap().unwrap().enabled);

        store
            .update_server_proxy("srv-1", ProxyMode::Direct, None)
            .unwrap();
        let proxied = store.get_server("srv-1").unwrap().unwrap();
        assert_eq!(proxied.proxy_mode, ProxyMode::Direct);
        assert_eq!(proxied.custom_proxy_url, None);

        store
            .update_server_proxy("srv-1", ProxyMode::Custom, Some("  socks5://127.0.0.1:1080  ".into()))
            .unwrap();
        let proxied2 = store.get_server("srv-1").unwrap().unwrap();
        assert_eq!(proxied2.proxy_mode, ProxyMode::Custom);
        assert_eq!(
            proxied2.custom_proxy_url.as_deref(),
            Some("socks5://127.0.0.1:1080")
        );

        // 级联删除
        store.delete_server("srv-1").unwrap();
        assert!(store.list_servers().unwrap().is_empty());
    }

    #[test]
    fn history_and_settings_roundtrip() {
        use beaver_core::{Anime4kPreset, AppPlaybackPrefs, HdrMode, VideoBackend};

        let db = Database::open_in_memory().unwrap();
        let history = HistoryStore::new(db.clone());
        history
            .upsert_progress("s1", "item-1", Some("series-1"), "沙丘2", 345.5, 7200.0)
            .unwrap();
        assert_eq!(history.get_progress("s1", "item-1").unwrap(), Some(345.5));
        assert_eq!(history.list_recent(10).unwrap().len(), 1);
        assert_eq!(history.list_recent_for_server("s1", 10).unwrap().len(), 1);
        assert_eq!(history.list_recent_for_server("other", 10).unwrap().len(), 0);
        let lw = history.last_watched_by_server().unwrap();
        assert!(lw.contains_key("s1"));

        let settings = SettingsStore::new(db);
        settings.set_string("theme", "dark").unwrap();
        assert_eq!(settings.get_string("theme").unwrap(), Some("dark".into()));

        let prefs = AppPlaybackPrefs {
            video_backend: VideoBackend::Vulkan,
            hdr_mode: HdrMode::ForceSdrToneMap,
            anime4k_preset: Anime4kPreset::ModeBFast,
            image_cache_budget_mb: 256,
        };
        settings.set_json("playback_prefs", &prefs).unwrap();
        assert_eq!(
            settings.get_json::<AppPlaybackPrefs>("playback_prefs").unwrap(),
            Some(prefs)
        );
    }

    #[test]
    fn image_cache_put_hit_and_prune() {
        let tmp = std::env::temp_dir().join(format!("beaver_img_cache_{}", Uuid::new_v4()));
        let cache = ImageDiskCache::open(&tmp).unwrap();

        let p1 = cache.put_bytes("https://a/1.jpg", &vec![1u8; 600]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let p2 = cache.put_bytes("https://a/2.jpg", &vec![2u8; 600]).unwrap();
        assert!(cache.get_cached_path("https://a/1.jpg").is_some());
        assert_eq!(p1.exists(), true);
        assert_eq!(p2.exists(), true);
        assert_eq!(cache.total_size_bytes().unwrap(), (2, 1200));

        let removed = cache.prune_to_budget(700).unwrap();
        assert_eq!(removed, 1);
        assert!(cache.get_cached_path("https://a/1.jpg").is_none());
        assert!(cache.get_cached_path("https://a/2.jpg").is_some());
        assert_eq!(cache.total_size_bytes().unwrap(), (1, 600));

        let cleared = cache.clear_all().unwrap();
        assert_eq!(cleared, 1);
        assert_eq!(cache.total_size_bytes().unwrap(), (0, 0));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn image_cache_ttl_expiry_works() {
        let tmp = std::env::temp_dir().join(format!("beaver_img_ttl_{}", Uuid::new_v4()));
        let cache = ImageDiskCache::open(&tmp).unwrap();

        cache.put_bytes("https://a/1.jpg", &vec![1u8; 128]).unwrap();
        let sub = tmp.join("trickplay");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("thumb_0.jpg"), vec![2u8; 256]).unwrap();
        assert_eq!(cache.total_size_bytes().unwrap(), (2, 384));

        assert_eq!(cache.prune_expired(0).unwrap(), 0);
        assert!(cache.get_cached_path_with_ttl("https://a/1.jpg", 30).is_some());

        std::thread::sleep(Duration::from_millis(25));
        let removed = cache
            .prune_expired_older_than(Duration::from_millis(10))
            .unwrap();
        assert_eq!(removed, 2);
        assert_eq!(cache.total_size_bytes().unwrap(), (0, 0));
        assert!(!sub.exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
