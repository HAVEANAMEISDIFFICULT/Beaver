use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use beaver_core::ProxyMode;
use beaver_net::HttpClientPool;
use beaver_storage::ImageDiskCache;
use tracing::debug;

use crate::color_extract::{AccentPalette, extract_palette_from_bytes};
use crate::hero_blur::{
    CANVAS_BG_RGB, build_cropped_avatar_png, build_hero_progressive_blur,
};

const MAX_MEMORY_ENTRIES: usize = 320;
const FAILED_RETRY_COOLDOWN: Duration = Duration::from_secs(60);
const HERO_BLUR_CACHE_PREFIX: &str = "hero_blur_v1::";
const AVATAR_CIRCLE_CACHE_PREFIX: &str = "avatar_circle_v1::";
const AVATAR_CARD_CACHE_PREFIX: &str = "avatar_card_v1::";

#[derive(Debug, Clone)]
pub struct ImageEntry {
    pub path: PathBuf,
    pub palette: Option<AccentPalette>,
}

struct LoaderInner {
    entries: HashMap<String, ImageEntry>,
    order: VecDeque<String>,
    inflight: HashSet<String>,
    /// 记录近期下载/处理失败的键与时间戳，避免失败图片长期闪烁流光或高频重试
    failed: HashMap<String, Instant>,
}

impl LoaderInner {
    fn insert(&mut self, key: String, entry: ImageEntry) {
        if !self.entries.contains_key(&key) {
            if self.order.len() >= MAX_MEMORY_ENTRIES
                && let Some(oldest) = self.order.pop_front()
            {
                self.entries.remove(&oldest);
            }
            self.order.push_back(key.clone());
        }
        self.entries.insert(key, entry);
    }
}

/// 受限内存 + 磁盘 LRU + TTL 过期 + 按服务器代理分流的异步图片加载器（含 Hero 向下渐进模糊）
#[derive(Clone)]
pub struct PosterImageLoader {
    disk_cache: Arc<ImageDiskCache>,
    http_pool: HttpClientPool,
    runtime: tokio::runtime::Handle,
    ttl_days: Arc<AtomicU32>,
    inner: Arc<Mutex<LoaderInner>>,
}

impl PosterImageLoader {
    pub fn new(
        disk_cache: Arc<ImageDiskCache>,
        http_pool: HttpClientPool,
        runtime: tokio::runtime::Handle,
    ) -> Self {
        Self {
            disk_cache,
            http_pool,
            runtime,
            ttl_days: Arc::new(AtomicU32::new(30)),
            inner: Arc::new(Mutex::new(LoaderInner {
                entries: HashMap::new(),
                order: VecDeque::new(),
                inflight: HashSet::new(),
                failed: HashMap::new(),
            })),
        }
    }

    /// 更新图片缓存 TTL（`0` 表示永不过期）
    pub fn set_ttl_days(&self, days: u32) {
        self.ttl_days.store(days, Ordering::Relaxed);
    }

    /// 清空内存索引，确保磁盘清理或过期淘汰后不再引用已删除文件路径
    pub fn clear_memory_cache(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.entries.clear();
            guard.order.clear();
            guard.failed.clear();
        }
    }

    /// 是否存在仍在下载/处理中的图片请求（用于驱动流光动画按需请求帧）
    pub fn has_inflight(&self) -> bool {
        self.inner
            .lock()
            .map(|guard| !guard.inflight.is_empty())
            .unwrap_or(false)
    }

    /// 判断指定图片 URL 是否正在异步加载中
    pub fn is_loading(&self, url: &str) -> bool {
        if url.trim().is_empty() {
            return false;
        }
        self.inner
            .lock()
            .map(|guard| guard.inflight.contains(url))
            .unwrap_or(false)
    }

    /// 判断指定演职人员头像 URL 是否正在下载/裁剪预处理中
    pub fn is_avatar_loading(&self, url: &str, is_circle: bool) -> bool {
        if url.trim().is_empty() {
            return false;
        }
        let prefix = if is_circle {
            AVATAR_CIRCLE_CACHE_PREFIX
        } else {
            AVATAR_CARD_CACHE_PREFIX
        };
        let avatar_key = format!("{prefix}{url}");
        self.inner
            .lock()
            .map(|guard| guard.inflight.contains(&avatar_key))
            .unwrap_or(false)
    }

    fn is_recently_failed(&self, key: &str) -> bool {
        let Ok(mut guard) = self.inner.lock() else {
            return false;
        };
        if let Some(&failed_at) = guard.failed.get(key) {
            if failed_at.elapsed() < FAILED_RETRY_COOLDOWN {
                return true;
            }
            guard.failed.remove(key);
        }
        false
    }

    /// 立即尝试读取已缓存路径与色板（命中零 IO 阻塞）
    pub fn get_cached(&self, cache_key: &str) -> Option<ImageEntry> {
        if let Ok(guard) = self.inner.lock()
            && let Some(entry) = guard.entries.get(cache_key)
        {
            return Some(entry.clone());
        }
        let ttl_days = self.ttl_days.load(Ordering::Relaxed);
        if let Some(path) = self.disk_cache.get_cached_path_with_ttl(cache_key, ttl_days) {
            let entry = ImageEntry {
                path,
                palette: None,
            };
            if let Ok(mut guard) = self.inner.lock() {
                guard.insert(cache_key.to_string(), entry.clone());
            }
            return Some(entry);
        }
        None
    }

    /// 请求普通图片（海报 / Logo）
    pub fn request_image(
        &self,
        url: String,
        proxy_mode: ProxyMode,
        custom_proxy: Option<String>,
        extract_palette: bool,
    ) -> Option<ImageEntry> {
        if url.trim().is_empty() {
            return None;
        }
        if let Some(entry) = self.get_cached(&url) {
            if extract_palette && entry.palette.is_none() {
                self.spawn_palette_extract(url, entry.path.clone());
            }
            return Some(entry);
        }

        if self.is_recently_failed(&url) || !self.mark_inflight(&url) {
            return None;
        }

        let disk = Arc::clone(&self.disk_cache);
        let pool = self.http_pool.clone();
        let inner = Arc::clone(&self.inner);
        let url_c = url.clone();

        self.runtime.spawn(async move {
            let res = async {
                let client = pool.get_or_build(proxy_mode, custom_proxy.as_deref(), true)?;
                let resp = client.get(&url_c).send().await?;
                if !resp.status().is_success() {
                    return Err(format!("HTTP {}", resp.status().as_u16()).into());
                }
                let bytes = resp.bytes().await?;
                let path = disk.put_bytes(&url_c, &bytes)?;
                let palette = if extract_palette {
                    extract_palette_from_bytes(&bytes)
                } else {
                    None
                };
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(ImageEntry { path, palette })
            }
            .await;

            if let Ok(mut guard) = inner.lock() {
                guard.inflight.remove(&url_c);
                match res {
                    Ok(entry) => {
                        guard.failed.remove(&url_c);
                        guard.insert(url_c, entry);
                    }
                    Err(e) => {
                        guard.failed.insert(url_c.clone(), Instant::now());
                        debug!("图片下载失败 {url_c}: {e}");
                    }
                }
            }
        });

        None
    }

    /// 请求经过「顶部锐利 → 向下渐进高斯模糊 → 无缝融入深石墨底色」处理后的 Hero 大封面图
    pub fn request_hero_blurred_image(
        &self,
        url: String,
        proxy_mode: ProxyMode,
        custom_proxy: Option<String>,
    ) -> Option<ImageEntry> {
        if url.trim().is_empty() {
            return None;
        }
        let blurred_key = format!("{HERO_BLUR_CACHE_PREFIX}{url}");
        if let Some(entry) = self.get_cached(&blurred_key) {
            return Some(entry);
        }

        if self.is_recently_failed(&blurred_key) || !self.mark_inflight(&blurred_key) {
            return None;
        }

        let disk = Arc::clone(&self.disk_cache);
        let pool = self.http_pool.clone();
        let inner = Arc::clone(&self.inner);
        let url_c = url.clone();
        let key_c = blurred_key.clone();
        let ttl_days = self.ttl_days.load(Ordering::Relaxed);

        self.runtime.spawn(async move {
            let res = async {
                let raw_bytes = if let Some(cached_raw) = disk.get_cached_path_with_ttl(&url_c, ttl_days) {
                    std::fs::read(&cached_raw)?
                } else {
                    let client = pool.get_or_build(proxy_mode, custom_proxy.as_deref(), true)?;
                    let resp = client.get(&url_c).send().await?;
                    if !resp.status().is_success() {
                        return Err(format!("HTTP {}", resp.status().as_u16()).into());
                    }
                    let b = resp.bytes().await?.to_vec();
                    let _ = disk.put_bytes(&url_c, &b);
                    b
                };

                let blur_res = tokio::task::spawn_blocking(move || {
                    let palette = extract_palette_from_bytes(&raw_bytes);
                    let processed =
                        build_hero_progressive_blur(&raw_bytes, CANVAS_BG_RGB).unwrap_or(raw_bytes);
                    (processed, palette)
                })
                .await?;

                let path = disk.put_bytes(&key_c, &blur_res.0)?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(ImageEntry {
                    path,
                    palette: blur_res.1,
                })
            }
            .await;

            if let Ok(mut guard) = inner.lock() {
                guard.inflight.remove(&key_c);
                match res {
                    Ok(entry) => {
                        guard.failed.remove(&key_c);
                        guard.insert(key_c, entry);
                    }
                    Err(e) => {
                        guard.failed.insert(key_c, Instant::now());
                        debug!("Hero 渐进模糊图生成失败 {url_c}: {e}");
                    }
                }
            }
        });

        None
    }

    /// 请求经过人像靠上裁剪 + SDF 抗锯齿圆形/圆角透明遮罩预处理后的演职员头像
    pub fn request_avatar_image(
        &self,
        url: String,
        proxy_mode: ProxyMode,
        custom_proxy: Option<String>,
        is_circle: bool,
    ) -> Option<ImageEntry> {
        if url.trim().is_empty() {
            return None;
        }
        let prefix = if is_circle {
            AVATAR_CIRCLE_CACHE_PREFIX
        } else {
            AVATAR_CARD_CACHE_PREFIX
        };
        let avatar_key = format!("{prefix}{url}");
        if let Some(entry) = self.get_cached(&avatar_key) {
            return Some(entry);
        }

        if self.is_recently_failed(&avatar_key) || !self.mark_inflight(&avatar_key) {
            return None;
        }

        let disk = Arc::clone(&self.disk_cache);
        let pool = self.http_pool.clone();
        let inner = Arc::clone(&self.inner);
        let url_c = url.clone();
        let key_c = avatar_key.clone();
        let ttl_days = self.ttl_days.load(Ordering::Relaxed);

        self.runtime.spawn(async move {
            let res = async {
                let raw_bytes = if let Some(cached_raw) = disk.get_cached_path_with_ttl(&url_c, ttl_days) {
                    std::fs::read(&cached_raw)?
                } else {
                    let client = pool.get_or_build(proxy_mode, custom_proxy.as_deref(), true)?;
                    let resp = client.get(&url_c).send().await?;
                    if !resp.status().is_success() {
                        return Err(format!("HTTP {}", resp.status().as_u16()).into());
                    }
                    let b = resp.bytes().await?.to_vec();
                    let _ = disk.put_bytes(&url_c, &b);
                    b
                };

                let (tw, th, radius) = if is_circle {
                    (160u32, 160u32, 80.0f32)
                } else {
                    (176u32, 216u32, 28.0f32)
                };
                let processed = tokio::task::spawn_blocking(move || {
                    build_cropped_avatar_png(&raw_bytes, tw, th, radius).unwrap_or(raw_bytes)
                })
                .await?;

                let path = disk.put_bytes(&key_c, &processed)?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(ImageEntry {
                    path,
                    palette: None,
                })
            }
            .await;

            if let Ok(mut guard) = inner.lock() {
                guard.inflight.remove(&key_c);
                match res {
                    Ok(entry) => {
                        guard.failed.remove(&key_c);
                        guard.insert(key_c, entry);
                    }
                    Err(e) => {
                        guard.failed.insert(key_c, Instant::now());
                        debug!("演职员头像预处理失败 {url_c}: {e}");
                    }
                }
            }
        });

        None
    }

    fn mark_inflight(&self, key: &str) -> bool {
        if let Ok(mut guard) = self.inner.lock() {
            guard.inflight.insert(key.to_string())
        } else {
            false
        }
    }

    fn spawn_palette_extract(&self, url: String, path: PathBuf) {
        let inflight_key = format!("pal:{url}");
        if !self.mark_inflight(&inflight_key) {
            return;
        }
        let inner = Arc::clone(&self.inner);
        self.runtime.spawn_blocking(move || {
            let pal = std::fs::read(&path)
                .ok()
                .and_then(|b| extract_palette_from_bytes(&b));
            if let Ok(mut guard) = inner.lock() {
                guard.inflight.remove(&inflight_key);
                if pal.is_some() {
                    guard.insert(url, ImageEntry { path, palette: pal });
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_inflight_and_failed_cooldown() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let tmp = std::env::temp_dir().join(format!("beaver_img_loader_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let cache = Arc::new(ImageDiskCache::open(&tmp).unwrap());
        let loader = PosterImageLoader::new(cache, HttpClientPool::new(), rt.handle().clone());

        assert!(!loader.has_inflight());
        assert!(!loader.is_loading("https://example.com/a.jpg"));
        assert!(loader.mark_inflight("https://example.com/a.jpg"));
        assert!(loader.has_inflight());
        assert!(loader.is_loading("https://example.com/a.jpg"));
        assert!(!loader.is_avatar_loading("https://example.com/a.jpg", true));
        assert!(loader.mark_inflight(&format!("{AVATAR_CIRCLE_CACHE_PREFIX}https://example.com/p.jpg")));
        assert!(loader.is_avatar_loading("https://example.com/p.jpg", true));

        // 近期失败键处于冷却期，过期后自动解除
        {
            let mut g = loader.inner.lock().unwrap();
            g.failed.insert("https://example.com/fail.jpg".into(), Instant::now());
            g.failed.insert(
                "https://example.com/old.jpg".into(),
                Instant::now() - FAILED_RETRY_COOLDOWN - Duration::from_secs(1),
            );
        }
        assert!(loader.is_recently_failed("https://example.com/fail.jpg"));
        assert!(!loader.is_recently_failed("https://example.com/old.jpg"));

        loader.clear_memory_cache();
        assert!(!loader.is_recently_failed("https://example.com/fail.jpg"));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
