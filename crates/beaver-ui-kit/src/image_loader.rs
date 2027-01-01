use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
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

const MAX_MEMORY_ENTRIES: usize = 2048;
const LRU_EVICT_BATCH: usize = 256;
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
    /// 键 → `(缓存项, 最近访问序号)`，实现 O(1) 访问续期与批量真 LRU 淘汰
    entries: HashMap<String, (ImageEntry, u64)>,
    access_seq: u64,
    /// 后台磁盘探测 / 取色进行中（UI 仅按需驱动刷新，不触发流光动画避免已缓存图闪烁）
    disk_probing: HashSet<String>,
    /// 真正 HTTP 下载或图像预处理进行中（驱动流光动画与按需刷新）
    downloading: HashSet<String>,
    /// 记录近期下载/处理失败的键与时间戳，避免失败图片长期闪烁流光或高频重试
    failed: HashMap<String, Instant>,
    max_entries: usize,
    evict_batch: usize,
}

impl LoaderInner {
    fn next_seq(&mut self) -> u64 {
        self.access_seq = self.access_seq.wrapping_add(1);
        self.access_seq
    }

    fn get(&mut self, key: &str) -> Option<ImageEntry> {
        let seq = self.next_seq();
        let val = self.entries.get_mut(key)?;
        val.1 = seq;
        Some(val.0.clone())
    }

    fn insert(&mut self, key: String, entry: ImageEntry) {
        let seq = self.next_seq();
        if let Some(slot) = self.entries.get_mut(&key) {
            *slot = (entry, seq);
            return;
        }
        if self.entries.len() >= self.max_entries {
            self.evict_lru();
        }
        self.entries.insert(key, (entry, seq));
    }

    fn evict_lru(&mut self) {
        let target = self.evict_batch.min(self.entries.len());
        if target == 0 {
            return;
        }
        let mut keys_by_age: Vec<(u64, String)> = self
            .entries
            .iter()
            .map(|(k, (_, seq))| (*seq, k.clone()))
            .collect();
        if target < keys_by_age.len() {
            keys_by_age.select_nth_unstable_by_key(target, |(seq, _)| *seq);
        }
        for (_, k) in keys_by_age.into_iter().take(target) {
            self.entries.remove(&k);
        }
    }
}

/// 受限真 LRU 内存 + 异步磁盘探测 + TTL 过期 + 按服务器代理分流的异步图片加载器
#[derive(Clone)]
pub struct PosterImageLoader {
    disk_cache: Arc<ImageDiskCache>,
    http_pool: HttpClientPool,
    runtime: tokio::runtime::Handle,
    ttl_days: Arc<AtomicU32>,
    completed_gen: Arc<AtomicU64>,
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
            completed_gen: Arc::new(AtomicU64::new(0)),
            inner: Arc::new(Mutex::new(LoaderInner {
                entries: HashMap::new(),
                access_seq: 0,
                disk_probing: HashSet::new(),
                downloading: HashSet::new(),
                failed: HashMap::new(),
                max_entries: MAX_MEMORY_ENTRIES,
                evict_batch: LRU_EVICT_BATCH,
            })),
        }
    }

    /// 每次有异步探测、下载、预处理或色板提取完成时递增，供 UI 轮询按需刷新
    pub fn completed_generation(&self) -> u64 {
        self.completed_gen.load(Ordering::Relaxed)
    }

    /// 更新图片缓存 TTL（`0` 表示永不过期）
    pub fn set_ttl_days(&self, days: u32) {
        self.ttl_days.store(days, Ordering::Relaxed);
    }

    /// 清空内存索引，确保磁盘清理或过期淘汰后不再引用已删除文件路径
    pub fn clear_memory_cache(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.entries.clear();
            guard.failed.clear();
        }
        self.completed_gen.fetch_add(1, Ordering::Relaxed);
    }

    /// 是否存在仍在磁盘探测或网络下载中的图片请求（用于按需驱动帧刷新）
    pub fn has_inflight(&self) -> bool {
        self.inner
            .lock()
            .map(|guard| !guard.downloading.is_empty() || !guard.disk_probing.is_empty())
            .unwrap_or(false)
    }

    /// 判断指定图片 URL 是否正在网络下载中（磁盘探测阶段不触发流光动画，避免闪烁）
    pub fn is_loading(&self, url: &str) -> bool {
        if url.trim().is_empty() {
            return false;
        }
        self.inner
            .lock()
            .map(|guard| guard.downloading.contains(url))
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
            .map(|guard| guard.downloading.contains(&avatar_key))
            .unwrap_or(false)
    }

    /// 纯内存 LRU 查询（绝不在 UI 渲染线程执行同步磁盘 syscall）
    pub fn get_cached(&self, cache_key: &str) -> Option<ImageEntry> {
        self.inner
            .lock()
            .ok()
            .and_then(|mut guard| guard.get(cache_key))
    }

    /// 若未处于冷却/探测/下载状态，则标记为后台磁盘探测开始
    fn try_begin_probe(&self, key: &str) -> bool {
        let Ok(mut guard) = self.inner.lock() else {
            return false;
        };
        if let Some(&failed_at) = guard.failed.get(key) {
            if failed_at.elapsed() < FAILED_RETRY_COOLDOWN {
                return false;
            }
            guard.failed.remove(key);
        }
        if guard.downloading.contains(key) || guard.disk_probing.contains(key) {
            return false;
        }
        guard.disk_probing.insert(key.to_string())
    }

    fn transition_probe_to_download(&self, key: &str) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.disk_probing.remove(key);
            guard.downloading.insert(key.to_string());
        }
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

        if !self.try_begin_probe(&url) {
            return None;
        }

        let disk = Arc::clone(&self.disk_cache);
        let pool = self.http_pool.clone();
        let inner = Arc::clone(&self.inner);
        let completed_gen = Arc::clone(&self.completed_gen);
        let url_c = url.clone();
        let ttl_days = self.ttl_days.load(Ordering::Relaxed);
        let loader_self = self.clone();

        self.runtime.spawn(async move {
            // 第一阶段：在阻塞线程池探测本地磁盘缓存（若命中并需要色板，顺便读取并提取）
            let disk_for_probe = Arc::clone(&disk);
            let url_for_probe = url_c.clone();
            let probe_res = tokio::task::spawn_blocking(move || {
                let path = disk_for_probe.get_cached_path_with_ttl(&url_for_probe, ttl_days)?;
                let palette = if extract_palette {
                    std::fs::read(&path)
                        .ok()
                        .and_then(|b| extract_palette_from_bytes(&b))
                } else {
                    None
                };
                Some(ImageEntry { path, palette })
            })
            .await
            .ok()
            .flatten();

            if let Some(entry) = probe_res {
                if let Ok(mut guard) = inner.lock() {
                    guard.disk_probing.remove(&url_c);
                    guard.failed.remove(&url_c);
                    guard.insert(url_c, entry);
                }
                completed_gen.fetch_add(1, Ordering::Relaxed);
                return;
            }

            // 第二阶段：磁盘未命中，转入真正的网络下载状态
            loader_self.transition_probe_to_download(&url_c);
            let res = async {
                let client = pool.get_or_build(proxy_mode, custom_proxy.as_deref(), true)?;
                let resp = client.get(&url_c).send().await?;
                if !resp.status().is_success() {
                    return Err(format!("HTTP {}", resp.status().as_u16()).into());
                }
                let bytes = resp.bytes().await?;
                let disk_w = Arc::clone(&disk);
                let url_w = url_c.clone();
                let entry = tokio::task::spawn_blocking(move || {
                    let path = disk_w.put_bytes(&url_w, &bytes)?;
                    let palette = if extract_palette {
                        extract_palette_from_bytes(&bytes)
                    } else {
                        None
                    };
                    Ok::<_, Box<dyn std::error::Error + Send + Sync>>(ImageEntry { path, palette })
                })
                .await??;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(entry)
            }
            .await;

            if let Ok(mut guard) = inner.lock() {
                guard.downloading.remove(&url_c);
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
            completed_gen.fetch_add(1, Ordering::Relaxed);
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

        if !self.try_begin_probe(&blurred_key) {
            return None;
        }

        let disk = Arc::clone(&self.disk_cache);
        let pool = self.http_pool.clone();
        let inner = Arc::clone(&self.inner);
        let completed_gen = Arc::clone(&self.completed_gen);
        let url_c = url.clone();
        let key_c = blurred_key.clone();
        let ttl_days = self.ttl_days.load(Ordering::Relaxed);
        let loader_self = self.clone();

        self.runtime.spawn(async move {
            let disk_p = Arc::clone(&disk);
            let key_p = key_c.clone();
            let cached_blur = tokio::task::spawn_blocking(move || {
                disk_p.get_cached_path_with_ttl(&key_p, ttl_days)
            })
            .await
            .ok()
            .flatten();

            if let Some(path) = cached_blur {
                if let Ok(mut guard) = inner.lock() {
                    guard.disk_probing.remove(&key_c);
                    guard.failed.remove(&key_c);
                    guard.insert(
                        key_c,
                        ImageEntry {
                            path,
                            palette: None,
                        },
                    );
                }
                completed_gen.fetch_add(1, Ordering::Relaxed);
                return;
            }

            loader_self.transition_probe_to_download(&key_c);
            let res = async {
                let disk_raw = Arc::clone(&disk);
                let url_raw = url_c.clone();
                let raw_cached = tokio::task::spawn_blocking(move || {
                    let p = disk_raw.get_cached_path_with_ttl(&url_raw, ttl_days)?;
                    std::fs::read(&p).ok()
                })
                .await
                .ok()
                .flatten();

                let raw_bytes = if let Some(b) = raw_cached {
                    b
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
                guard.downloading.remove(&key_c);
                match res {
                    Ok(entry) => {
                        guard.failed.remove(&key_c);
                        guard.insert(key_c, entry);
                    }
                    Err(e) => {
                        guard.failed.insert(key_c.clone(), Instant::now());
                        debug!("Hero 渐进模糊图生成失败 {url_c}: {e}");
                    }
                }
            }
            completed_gen.fetch_add(1, Ordering::Relaxed);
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

        if !self.try_begin_probe(&avatar_key) {
            return None;
        }

        let disk = Arc::clone(&self.disk_cache);
        let pool = self.http_pool.clone();
        let inner = Arc::clone(&self.inner);
        let completed_gen = Arc::clone(&self.completed_gen);
        let url_c = url.clone();
        let key_c = avatar_key.clone();
        let ttl_days = self.ttl_days.load(Ordering::Relaxed);
        let loader_self = self.clone();

        self.runtime.spawn(async move {
            let disk_p = Arc::clone(&disk);
            let key_p = key_c.clone();
            let cached_avatar = tokio::task::spawn_blocking(move || {
                disk_p.get_cached_path_with_ttl(&key_p, ttl_days)
            })
            .await
            .ok()
            .flatten();

            if let Some(path) = cached_avatar {
                if let Ok(mut guard) = inner.lock() {
                    guard.disk_probing.remove(&key_c);
                    guard.failed.remove(&key_c);
                    guard.insert(
                        key_c,
                        ImageEntry {
                            path,
                            palette: None,
                        },
                    );
                }
                completed_gen.fetch_add(1, Ordering::Relaxed);
                return;
            }

            loader_self.transition_probe_to_download(&key_c);
            let res = async {
                let disk_raw = Arc::clone(&disk);
                let url_raw = url_c.clone();
                let raw_cached = tokio::task::spawn_blocking(move || {
                    let p = disk_raw.get_cached_path_with_ttl(&url_raw, ttl_days)?;
                    std::fs::read(&p).ok()
                })
                .await
                .ok()
                .flatten();

                let raw_bytes = if let Some(b) = raw_cached {
                    b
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
                guard.downloading.remove(&key_c);
                match res {
                    Ok(entry) => {
                        guard.failed.remove(&key_c);
                        guard.insert(key_c, entry);
                    }
                    Err(e) => {
                        guard.failed.insert(key_c.clone(), Instant::now());
                        debug!("演职员头像预处理失败 {url_c}: {e}");
                    }
                }
            }
            completed_gen.fetch_add(1, Ordering::Relaxed);
        });

        None
    }

    fn spawn_palette_extract(&self, url: String, path: PathBuf) {
        let probe_key = format!("pal:{url}");
        if !self.try_begin_probe(&probe_key) {
            return;
        }
        let inner = Arc::clone(&self.inner);
        let completed_gen = Arc::clone(&self.completed_gen);
        self.runtime.spawn_blocking(move || {
            let pal = std::fs::read(&path)
                .ok()
                .and_then(|b| extract_palette_from_bytes(&b));
            if let Ok(mut guard) = inner.lock() {
                guard.disk_probing.remove(&probe_key);
                if pal.is_some() {
                    guard.insert(url, ImageEntry { path, palette: pal });
                }
            }
            completed_gen.fetch_add(1, Ordering::Relaxed);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_recently_failed(loader: &PosterImageLoader, key: &str) -> bool {
        let Ok(mut guard) = loader.inner.lock() else {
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

    fn mark_downloading_for_test(loader: &PosterImageLoader, key: &str) -> bool {
        loader
            .inner
            .lock()
            .unwrap()
            .downloading
            .insert(key.to_string())
    }

    #[test]
    fn tracks_inflight_and_failed_cooldown() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let tmp =
            std::env::temp_dir().join(format!("beaver_img_loader_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let cache = Arc::new(ImageDiskCache::open(&tmp).unwrap());
        let loader = PosterImageLoader::new(cache, HttpClientPool::new(), rt.handle().clone());

        assert!(!loader.has_inflight());
        assert!(!loader.is_loading("https://example.com/a.jpg"));
        assert!(loader.try_begin_probe("https://example.com/probe.jpg"));
        assert!(loader.has_inflight());
        // 磁盘探测阶段不触发流光动画
        assert!(!loader.is_loading("https://example.com/probe.jpg"));

        assert!(mark_downloading_for_test(&loader, "https://example.com/a.jpg"));
        assert!(loader.has_inflight());
        assert!(loader.is_loading("https://example.com/a.jpg"));
        assert!(!loader.is_avatar_loading("https://example.com/a.jpg", true));
        assert!(mark_downloading_for_test(
            &loader,
            &format!("{AVATAR_CIRCLE_CACHE_PREFIX}https://example.com/p.jpg")
        ));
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
        assert!(is_recently_failed(&loader, "https://example.com/fail.jpg"));
        assert!(!is_recently_failed(&loader, "https://example.com/old.jpg"));

        loader.clear_memory_cache();
        assert!(!is_recently_failed(&loader, "https://example.com/fail.jpg"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn lru_evicts_least_recently_used_entry() {
        let mut inner = LoaderInner {
            entries: HashMap::new(),
            access_seq: 0,
            disk_probing: HashSet::new(),
            downloading: HashSet::new(),
            failed: HashMap::new(),
            max_entries: 3,
            evict_batch: 1,
        };
        let mk = |name: &str| ImageEntry {
            path: PathBuf::from(name),
            palette: None,
        };
        inner.insert("a".into(), mk("a"));
        inner.insert("b".into(), mk("b"));
        inner.insert("c".into(), mk("c"));
        // 续期 "a"，使 "b" 成为最久未访问项
        assert!(inner.get("a").is_some());
        inner.insert("d".into(), mk("d"));

        assert!(inner.get("a").is_some(), "最近访问的 a 应被保留");
        assert!(inner.get("b").is_none(), "最久未访问的 b 应被淘汰");
        assert!(inner.get("c").is_some());
        assert!(inner.get("d").is_some());
    }

    #[tokio::test]
    async fn request_image_resolves_disk_cache_async_and_bumps_generation() {
        let tmp = std::env::temp_dir().join(format!(
            "beaver_img_loader_async_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let cache = Arc::new(ImageDiskCache::open(&tmp).unwrap());
        let url = "https://example.com/cached.jpg".to_string();
        cache.put_bytes(&url, b"fake-jpeg-bytes").unwrap();

        let loader = PosterImageLoader::new(
            cache,
            HttpClientPool::new(),
            tokio::runtime::Handle::current(),
        );
        let gen0 = loader.completed_generation();
        // 首次纯内存未命中返回 None，并异步启动磁盘探测
        assert!(loader.request_image(url.clone(), ProxyMode::Direct, None, false).is_none());
        assert!(!loader.is_loading(&url));

        for _ in 0..50 {
            if loader.completed_generation() > gen0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(loader.completed_generation() > gen0);
        let entry = loader.get_cached(&url).expect("应已异步回填内存 LRU");
        assert!(entry.path.is_file());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
