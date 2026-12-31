use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::db::StorageError;

/// 默认接口数据磁盘缓存目录：`<便携 data>\cache\data`
pub fn default_data_cache_dir() -> PathBuf {
    beaver_core::data_cache_dir()
}

#[derive(Debug, Serialize, Deserialize)]
struct CacheEnvelope<T> {
    cached_at_unix: u64,
    data: T,
}

/// 基于 SHA-256 键与 TTL 过期策略的接口数据磁盘缓存（用于 Stale-While-Revalidate 秒开）
#[derive(Clone)]
pub struct DataDiskCache {
    dir: PathBuf,
}

impl DataDiskCache {
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, StorageError> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    pub fn cache_dir(&self) -> &Path {
        &self.dir
    }

    fn key_hash(key: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(key.as_bytes());
        hex::encode(hasher.finalize())
    }

    pub fn path_for_key(&self, key: &str) -> PathBuf {
        let hash = Self::key_hash(key);
        self.dir.join(format!("{hash}.json"))
    }

    fn now_unix_secs() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    /// 读取 JSON 缓存并校验 TTL（`max_age_days == 0` 表示永不过期）；过期或损坏时自动删除旧文件
    pub fn get_json<T: DeserializeOwned>(&self, key: &str, max_age_days: u32) -> Option<T> {
        let path = self.path_for_key(key);
        let bytes = std::fs::read(&path).ok()?;
        let env: CacheEnvelope<T> = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(_) => {
                let _ = std::fs::remove_file(&path);
                return None;
            }
        };
        if max_age_days > 0 {
            let max_age_secs = u64::from(max_age_days).saturating_mul(86_400);
            let age = Self::now_unix_secs().saturating_sub(env.cached_at_unix);
            if age > max_age_secs {
                let _ = std::fs::remove_file(&path);
                return None;
            }
        }
        Some(env.data)
    }

    /// 原子写入 JSON 缓存（唯一 UUID 临时文件后 `rename`，避免并发写入损坏）
    pub fn put_json<T: Serialize>(&self, key: &str, value: &T) -> Result<PathBuf, StorageError> {
        std::fs::create_dir_all(&self.dir)?;
        let hash = Self::key_hash(key);
        let target = self.dir.join(format!("{hash}.json"));
        let tmp = self.dir.join(format!("{hash}.{}.tmp", Uuid::new_v4()));
        let env = CacheEnvelope {
            cached_at_unix: Self::now_unix_secs(),
            data: value,
        };
        let bytes = serde_json::to_vec(&env)?;
        if let Err(e) = std::fs::write(&tmp, &bytes) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        if let Err(e) = std::fs::rename(&tmp, &target) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        Ok(target)
    }

    /// 按过期天数清理超时数据缓存文件（`max_age_days == 0` 表示永不过期）
    pub fn prune_expired(&self, max_age_days: u32) -> Result<usize, StorageError> {
        if max_age_days == 0 {
            return Ok(0);
        }
        let max_age = Duration::from_secs(u64::from(max_age_days).saturating_mul(86_400));
        self.prune_expired_older_than(max_age)
    }

    /// 按精确时长清理超过 `max_age` 未更新的缓存文件
    pub fn prune_expired_older_than(&self, max_age: Duration) -> Result<usize, StorageError> {
        if !self.dir.exists() {
            return Ok(0);
        }
        let now = SystemTime::now();
        let mut removed = 0usize;
        for entry in std::fs::read_dir(&self.dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let modified = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(UNIX_EPOCH);
            let age = now.duration_since(modified).unwrap_or(Duration::ZERO);
            if age > max_age && std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// 统计缓存目录下 `.json` 缓存文件数量与总字节数
    pub fn total_size_bytes(&self) -> Result<(usize, u64), StorageError> {
        if !self.dir.exists() {
            return Ok((0, 0));
        }
        let mut count = 0usize;
        let mut total = 0u64;
        for entry in std::fs::read_dir(&self.dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let meta = entry.metadata()?;
            count += 1;
            total = total.saturating_add(meta.len());
        }
        Ok((count, total))
    }

    /// 清空数据缓存目录下的所有缓存文件并返回删除个数
    pub fn clear_all(&self) -> Result<usize, StorageError> {
        if !self.dir.exists() {
            return Ok(0);
        }
        let mut removed = 0usize;
        for entry in std::fs::read_dir(&self.dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() && std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct SamplePayload {
        title: String,
        items: Vec<i32>,
    }

    #[test]
    fn data_cache_put_get_ttl_and_clear() {
        let tmp = std::env::temp_dir().join(format!("beaver_data_cache_{}", Uuid::new_v4()));
        let cache = DataDiskCache::open(&tmp).unwrap();

        let sample = SamplePayload {
            title: "测试影库".into(),
            items: vec![1, 2, 3],
        };
        cache.put_json("home:v1:srv=1", &sample).unwrap();
        let hit: Option<SamplePayload> = cache.get_json("home:v1:srv=1", 30);
        assert_eq!(hit, Some(sample.clone()));

        let (count, bytes) = cache.total_size_bytes().unwrap();
        assert_eq!(count, 1);
        assert!(bytes > 0);

        // max_age_days = 0 表示永不过期
        assert_eq!(cache.prune_expired(0).unwrap(), 0);
        assert!(cache.get_json::<SamplePayload>("home:v1:srv=1", 0).is_some());

        // 通过写入超旧 cached_at_unix 验证读取时 TTL 过期自动删除
        let stale_path = cache.path_for_key("home:v1:stale");
        let stale_env = serde_json::json!({
            "cached_at_unix": 1u64,
            "data": sample,
        });
        std::fs::write(&stale_path, serde_json::to_vec(&stale_env).unwrap()).unwrap();
        assert!(cache.get_json::<SamplePayload>("home:v1:stale", 1).is_none());
        assert!(!stale_path.exists());

        // 通过精确时长验证 prune_expired_older_than
        cache.put_json("home:v1:old", &sample).unwrap();
        std::thread::sleep(Duration::from_millis(25));
        let removed = cache
            .prune_expired_older_than(Duration::from_millis(10))
            .unwrap();
        assert_eq!(removed, 2);
        assert_eq!(cache.total_size_bytes().unwrap(), (0, 0));

        cache.put_json("home:v1:a", &sample).unwrap();
        cache.put_json("home:v1:b", &sample).unwrap();
        assert_eq!(cache.clear_all().unwrap(), 2);
        assert_eq!(cache.total_size_bytes().unwrap(), (0, 0));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
