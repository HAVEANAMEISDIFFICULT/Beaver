use std::ffi::{CStr, CString, c_char, c_double, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use beaver_core::{HdrMode, SubAssOverride, SubtitleStylePreset, VideoBackend, VideoOutputDriver};
use serde::Deserialize;
use tracing::{debug, info, warn};

use crate::ffi::{
    LibMpv, MPV_EVENT_END_FILE, MPV_EVENT_FILE_LOADED, MPV_EVENT_NONE, MPV_EVENT_PROPERTY_CHANGE,
    MPV_EVENT_SHUTDOWN, MPV_EVENT_START_FILE, MPV_FORMAT_DOUBLE, MPV_FORMAT_FLAG, MPV_FORMAT_INT64,
    MPV_FORMAT_NONE, MpvError, MpvEventEndFile, MpvEventProperty, MpvHandle,
};

const REPLY_TIME_POS: u64 = 1;
const REPLY_DURATION: u64 = 2;
const REPLY_PAUSE: u64 = 3;
const REPLY_SPEED: u64 = 4;
const REPLY_PAUSED_FOR_CACHE: u64 = 5;
const REPLY_VOLUME: u64 = 6;
const REPLY_MUTE: u64 = 7;
const REPLY_TRACK_COUNT: u64 = 8;
const REPLY_AID: u64 = 9;
const REPLY_SID: u64 = 10;
const REPLY_SECONDARY_SID: u64 = 11;
const REPLY_CACHE_TIME: u64 = 12;
const REPLY_CHAPTER_COUNT: u64 = 13;
const REPLY_CACHE_SPEED: u64 = 14;

/// 媒体轨道类型
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MpvTrackKind {
    Video,
    Audio,
    Sub,
}

/// 视频画面缩放与宽高比模式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VideoScaleMode {
    #[default]
    Fit,
    FillCrop,
    Stretch,
    Ratio16x9,
    Ratio4x3,
    Ratio21x9,
}

impl VideoScaleMode {
    pub const ALL: &'static [Self] = &[
        Self::Fit,
        Self::FillCrop,
        Self::Stretch,
        Self::Ratio16x9,
        Self::Ratio4x3,
        Self::Ratio21x9,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Fit => "适应窗口",
            Self::FillCrop => "填充裁切",
            Self::Stretch => "拉伸铺满",
            Self::Ratio16x9 => "16:9",
            Self::Ratio4x3 => "4:3",
            Self::Ratio21x9 => "21:9",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fit => "fit",
            Self::FillCrop => "fill_crop",
            Self::Stretch => "stretch",
            Self::Ratio16x9 => "ratio_16x9",
            Self::Ratio4x3 => "ratio_4x3",
            Self::Ratio21x9 => "ratio_21x9",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "fill_crop" => Self::FillCrop,
            "stretch" => Self::Stretch,
            "ratio_16x9" => Self::Ratio16x9,
            "ratio_4x3" => Self::Ratio4x3,
            "ratio_21x9" => Self::Ratio21x9,
            _ => Self::Fit,
        }
    }
}

/// 实时解析自 `libmpv` `track-list` 的轨道信息
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MpvTrack {
    pub id: i64,
    pub kind: MpvTrackKind,
    pub title: Option<String>,
    pub lang: Option<String>,
    pub codec: Option<String>,
    pub selected: bool,
    pub main_selection: Option<i64>,
    pub external: bool,
    pub default: bool,
}

impl MpvTrack {
    /// 生成面向用户的可读轨道标签
    pub fn display_label(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(title) = self.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            parts.push(title.to_string());
        }
        if let Some(lang) = self.lang.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let lang_upper = lang.to_uppercase();
            if !parts.iter().any(|p| p.to_uppercase().contains(&lang_upper)) {
                parts.push(lang_upper);
            }
        }
        if parts.is_empty() {
            let prefix = match self.kind {
                MpvTrackKind::Video => "视频轨",
                MpvTrackKind::Audio => "音轨",
                MpvTrackKind::Sub => "字幕轨",
            };
            parts.push(format!("{prefix} #{}", self.id));
        }
        let mut extras: Vec<String> = Vec::new();
        if let Some(codec) = self.codec.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            extras.push(codec.to_uppercase());
        }
        if self.external {
            extras.push("外挂".to_string());
        }
        if self.default {
            extras.push("默认".to_string());
        }
        if extras.is_empty() {
            parts.join(" · ")
        } else {
            format!("{} ({})", parts.join(" · "), extras.join("/"))
        }
    }
}

/// 实时解析自 `libmpv` `chapter-list` 的内封章节节点
#[derive(Debug, Clone, PartialEq)]
pub struct MpvChapter {
    pub title: String,
    pub time_sec: f64,
}

#[derive(Debug, Deserialize)]
struct RawMpvChapter {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    time: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct RawMpvTrack {
    id: i64,
    #[serde(rename = "type")]
    track_type: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    lang: Option<String>,
    #[serde(default)]
    codec: Option<String>,
    #[serde(default)]
    selected: bool,
    #[serde(default, rename = "main-selection")]
    main_selection: Option<i64>,
    #[serde(default)]
    external: bool,
    #[serde(default)]
    default: bool,
}

/// 按优先级搜索 `libmpv-2.dll`：显式路径 → exe 同目录 → 工作区 runtime/ → 系统 PATH
pub fn find_libmpv_dll(explicit: Option<&Path>) -> Result<PathBuf, MpvError> {
    if let Some(p) = explicit
        && p.exists()
    {
        return Ok(p.to_path_buf());
    }

    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("libmpv-2.dll");
        if sibling.exists() {
            return Ok(sibling);
        }
        // 兼容 target/debug/deps、target/debug/build/<pkg>/<hash>/out 等层级向上回溯查找 runtime/
        for ancestor in dir.ancestors().take(8) {
            let candidate = ancestor.join("runtime").join("libmpv-2.dll");
            if candidate.exists() {
                return Ok(candidate);
            }
        }
    }

    if let Ok(cwd) = std::env::current_dir() {
        let candidate = cwd.join("runtime").join("libmpv-2.dll");
        if candidate.exists() {
            return Ok(candidate);
        }
    }

    // 回退给系统动态库搜索路径
    if Path::new("libmpv-2.dll").exists() {
        return Ok(PathBuf::from("libmpv-2.dll"));
    }

    Err(MpvError::DllNotFound)
}

/// 搜索 Anime4K 着色器目录 `assets/shaders`
pub fn find_shader_dir() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for ancestor in dir.ancestors().take(8) {
            let candidate = ancestor.join("assets").join("shaders");
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let candidate = cwd.join("assets").join("shaders");
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    None
}

/// 播放器初始化配置
#[derive(Debug, Clone)]
pub struct MpvConfig {
    /// 宿主窗口 HWND；传 `None` 时启用无头模式 (`vo=null`, `ao=null`) 供自动化测试
    pub wid: Option<i64>,
    pub vo_driver: VideoOutputDriver,
    pub video_backend: VideoBackend,
    pub d3d11_adapter: Option<String>,
    pub hdr_mode: HdrMode,
    pub disk_cache_dir: Option<PathBuf>,
    pub shader_paths: Vec<PathBuf>,
    pub explicit_dll_path: Option<PathBuf>,
    pub mpv_conf_path: Option<PathBuf>,
    pub input_conf_path: Option<PathBuf>,
    pub log_file_path: Option<PathBuf>,
}

impl Default for MpvConfig {
    fn default() -> Self {
        Self {
            wid: None,
            vo_driver: VideoOutputDriver::GpuNext,
            video_backend: VideoBackend::D3d11,
            d3d11_adapter: None,
            hdr_mode: HdrMode::AutoPassthrough,
            disk_cache_dir: None,
            shader_paths: Vec::new(),
            explicit_dll_path: None,
            mpv_conf_path: None,
            input_conf_path: None,
            log_file_path: None,
        }
    }
}

/// libmpv 异步属性与生命周期事件
#[derive(Debug, Clone)]
pub enum MpvEventNotification {
    StartFile,
    FileLoaded,
    EndFile { reason: i32, error: i32 },
    TimePos(f64),
    Duration(f64),
    Pause(bool),
    Speed(f64),
    PausedForCache(bool),
    Volume(f64),
    Mute(bool),
    CacheTime(f64),
    CacheSpeed(u64),
    ChaptersChanged,
    TracksChanged,
    Shutdown,
}

struct SendHandle(*mut MpvHandle);
// libmpv 官方文档保证 mpv_handle 的大部分操作本身线程安全
unsafe impl Send for SendHandle {}
unsafe impl Sync for SendHandle {}

/// 线程安全的 `libmpv` 实例封装
pub struct MpvPlayer {
    api: Arc<LibMpv>,
    handle: SendHandle,
    shutdown_flag: Arc<AtomicBool>,
    /// 保护 `mpv_terminate_destroy` 与其他后台线程并发 FFI 调用的生命周期读写锁
    alive: RwLock<bool>,
    event_thread: Mutex<Option<JoinHandle<()>>>,
}

impl MpvPlayer {
    pub fn new(config: MpvConfig) -> Result<(Self, mpsc::Receiver<MpvEventNotification>), MpvError> {
        let dll_path = find_libmpv_dll(config.explicit_dll_path.as_deref())?;
        info!("加载 libmpv 动态库: {}", dll_path.display());
        let api = LibMpv::load_from_path(&dll_path)?;
        let api_version = api.api_version();
        info!(
            "libmpv API 版本: {}.{} ({api_version})",
            api_version >> 16,
            api_version & 0xFFFF
        );

        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            return Err(MpvError::CreateFailed);
        }

        // 在 mpv_initialize 前应用基础选项
        let init_opts_res = (|| -> Result<(), MpvError> {
            api.set_opt_str(handle, "osc", "no")?;
            api.set_opt_str(handle, "osd-bar", "no")?;
            api.set_opt_str(handle, "osd-on-seek", "no")?;
            api.set_opt_str(handle, "osd-level", "1")?;
            let _ = api.set_opt_str(handle, "config", "no");
            api.set_opt_str(handle, "load-scripts", "yes")?;
            api.set_opt_str(handle, "load-stats-overlay", "yes")?;
            let _ = api.set_opt_str(handle, "ytdl", "no");
            let _ = api.set_opt_str(handle, "load-console", "no");
            let _ = api.set_opt_str(handle, "load-auto-profiles", "no");
            let _ = api.set_opt_str(handle, "load-select", "no");
            let _ = api.set_opt_str(handle, "load-positioning", "no");
            let _ = api.set_opt_str(handle, "load-commands", "no");
            let _ = api.set_opt_str(handle, "load-context-menu", "no");
            api.set_opt_str(handle, "input-default-bindings", "no")?;
            api.set_opt_str(handle, "input-vo-keyboard", "no")?;
            let _ = api.set_opt_str(handle, "input-cursor", "no");
            api.set_opt_str(handle, "keep-open", "yes")?;
            api.set_opt_str(handle, "terminal", "no")?;
            api.set_opt_str(handle, "volume-max", "200")?;

            if let Some(log_path) = &config.log_file_path {
                if let Some(parent) = log_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = api.set_opt_str(handle, "log-file", &log_path.to_string_lossy());
            }

            if let Some(conf) = &config.mpv_conf_path
                && conf.is_file()
                && std::fs::metadata(conf).map(|m| m.len() > 0).unwrap_or(false)
            {
                let _ = api.set_opt_str(handle, "include", &conf.to_string_lossy());
            }
            if let Some(iconf) = &config.input_conf_path
                && iconf.is_file()
                && std::fs::metadata(iconf).map(|m| m.len() > 0).unwrap_or(false)
            {
                let _ = api.set_opt_str(handle, "input-conf", &iconf.to_string_lossy());
            }

            if let Some(hwnd) = config.wid {
                api.set_opt_i64(handle, "wid", hwnd)?;
                api.set_opt_str(handle, "vo", config.vo_driver.mpv_vo())?;
                api.set_opt_str(handle, "gpu-api", config.video_backend.mpv_gpu_api())?;
                if let Some(adapter) = config
                    .d3d11_adapter
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let _ = api.set_opt_str(handle, "d3d11-adapter", adapter);
                }
                api.set_opt_str(handle, "hwdec", "auto-safe")?;
                api.set_opt_str(handle, "cache", "yes")?;
                api.set_opt_str(handle, "prefetch-playlist", "yes")?;

                match config.hdr_mode {
                    HdrMode::AutoPassthrough => {
                        api.set_opt_str(handle, "target-colorspace-hint", "yes")?;
                    }
                    HdrMode::ForceSdrToneMap => {
                        api.set_opt_str(handle, "target-colorspace-hint", "no")?;
                        api.set_opt_str(handle, "tone-mapping", "bt.2446a")?;
                        api.set_opt_str(handle, "hdr-compute-peak", "yes")?;
                    }
                }

                if let Some(cache_dir) = &config.disk_cache_dir {
                    let _ = std::fs::create_dir_all(cache_dir);
                    api.set_opt_str(handle, "cache-on-disk", "yes")?;
                    api.set_opt_str(
                        handle,
                        "demuxer-cache-dir",
                        &cache_dir.to_string_lossy(),
                    )?;
                } else {
                    api.set_opt_str(handle, "cache-on-disk", "no")?;
                }

                if !config.shader_paths.is_empty() {
                    let joined = join_shader_list(&config.shader_paths);
                    api.set_opt_str(handle, "glsl-shaders", &joined)?;
                }
            } else {
                // 无头测试模式
                api.set_opt_str(handle, "vo", "null")?;
                api.set_opt_str(handle, "ao", "null")?;
                api.set_opt_str(handle, "cache", "no")?;
            }

            let rc = unsafe { (api.initialize)(handle) };
            api.check(rc)?;

            // 注册属性观察
            observe_prop(&api, handle, REPLY_TIME_POS, "time-pos", MPV_FORMAT_DOUBLE)?;
            observe_prop(&api, handle, REPLY_DURATION, "duration", MPV_FORMAT_DOUBLE)?;
            observe_prop(&api, handle, REPLY_PAUSE, "pause", MPV_FORMAT_FLAG)?;
            observe_prop(&api, handle, REPLY_SPEED, "speed", MPV_FORMAT_DOUBLE)?;
            observe_prop(
                &api,
                handle,
                REPLY_PAUSED_FOR_CACHE,
                "paused-for-cache",
                MPV_FORMAT_FLAG,
            )?;
            observe_prop(&api, handle, REPLY_VOLUME, "volume", MPV_FORMAT_DOUBLE)?;
            observe_prop(&api, handle, REPLY_MUTE, "mute", MPV_FORMAT_FLAG)?;
            observe_prop(
                &api,
                handle,
                REPLY_CACHE_TIME,
                "demuxer-cache-time",
                MPV_FORMAT_DOUBLE,
            )?;
            let _ = observe_prop(
                &api,
                handle,
                REPLY_CACHE_SPEED,
                "cache-speed",
                MPV_FORMAT_INT64,
            );
            observe_prop(
                &api,
                handle,
                REPLY_CHAPTER_COUNT,
                "chapter-list/count",
                MPV_FORMAT_NONE,
            )?;
            // 仅触发轨道列表重新解析，无需解引用属性数据指针
            observe_prop(&api, handle, REPLY_TRACK_COUNT, "track-list/count", MPV_FORMAT_NONE)?;
            observe_prop(&api, handle, REPLY_AID, "aid", MPV_FORMAT_NONE)?;
            observe_prop(&api, handle, REPLY_SID, "sid", MPV_FORMAT_NONE)?;
            observe_prop(&api, handle, REPLY_SECONDARY_SID, "secondary-sid", MPV_FORMAT_NONE)?;
            Ok(())
        })();

        if let Err(err) = init_opts_res {
            unsafe { (api.terminate_destroy)(handle) };
            return Err(err);
        }

        let (tx, rx) = mpsc::channel();
        let shutdown_flag = Arc::new(AtomicBool::new(false));
        let thread_flag = Arc::clone(&shutdown_flag);
        let thread_api = Arc::clone(&api);
        let thread_handle_addr = handle as usize;

        let event_thread = thread::Builder::new()
            .name("beaver-mpv-events".into())
            .spawn(move || {
                let h = thread_handle_addr as *mut MpvHandle;
                let mut last_sent_cache_speed: u64 = 0;
                let mut last_speed_poll = Instant::now();
                let cache_speed_key = CString::new("cache-speed").unwrap();
                while !thread_flag.load(Ordering::Relaxed) {
                    let ev = unsafe { (thread_api.wait_event)(h, 0.25) };
                    if !thread_flag.load(Ordering::Relaxed)
                        && last_speed_poll.elapsed() >= Duration::from_millis(500)
                    {
                        last_speed_poll = Instant::now();
                        let mut raw_speed: i64 = 0;
                        let rc = unsafe {
                            (thread_api.get_property)(
                                h,
                                cache_speed_key.as_ptr(),
                                MPV_FORMAT_INT64,
                                (&mut raw_speed as *mut i64).cast::<c_void>(),
                            )
                        };
                        let polled = if rc >= 0 { raw_speed.max(0) as u64 } else { 0 };
                        if polled != last_sent_cache_speed {
                            last_sent_cache_speed = polled;
                            let _ = tx.send(MpvEventNotification::CacheSpeed(polled));
                        }
                    }
                    if ev.is_null() {
                        continue;
                    }
                    let event_id = unsafe { (*ev).event_id };
                    match event_id {
                        MPV_EVENT_NONE => continue,
                        MPV_EVENT_SHUTDOWN => {
                            let _ = tx.send(MpvEventNotification::Shutdown);
                            break;
                        }
                        MPV_EVENT_START_FILE => {
                            if last_sent_cache_speed != 0 {
                                last_sent_cache_speed = 0;
                                let _ = tx.send(MpvEventNotification::CacheSpeed(0));
                            }
                            let _ = tx.send(MpvEventNotification::StartFile);
                        }
                        MPV_EVENT_FILE_LOADED => {
                            let _ = tx.send(MpvEventNotification::FileLoaded);
                            let _ = tx.send(MpvEventNotification::TracksChanged);
                            let _ = tx.send(MpvEventNotification::ChaptersChanged);
                        }
                        MPV_EVENT_END_FILE => {
                            if last_sent_cache_speed != 0 {
                                last_sent_cache_speed = 0;
                                let _ = tx.send(MpvEventNotification::CacheSpeed(0));
                            }
                            let data = unsafe { (*ev).data as *const MpvEventEndFile };
                            let (reason, error) = if data.is_null() {
                                (0, 0)
                            } else {
                                unsafe { ((*data).reason, (*data).error) }
                            };
                            let _ = tx.send(MpvEventNotification::EndFile { reason, error });
                        }
                        MPV_EVENT_PROPERTY_CHANGE => {
                            let prop = unsafe { (*ev).data as *const MpvEventProperty };
                            let userdata = unsafe { (*ev).reply_userdata };
                            if matches!(
                                userdata,
                                REPLY_TRACK_COUNT | REPLY_AID | REPLY_SID | REPLY_SECONDARY_SID
                            ) {
                                let _ = tx.send(MpvEventNotification::TracksChanged);
                                continue;
                            }
                            if prop.is_null() {
                                continue;
                            }
                            let fmt = unsafe { (*prop).format };
                            let data_ptr = unsafe { (*prop).data };
                            if userdata == REPLY_CACHE_SPEED {
                                let bps = if data_ptr.is_null() || fmt == MPV_FORMAT_NONE {
                                    0
                                } else {
                                    match fmt {
                                        MPV_FORMAT_INT64 => {
                                            unsafe { (*(data_ptr as *const i64)).max(0) as u64 }
                                        }
                                        MPV_FORMAT_DOUBLE => {
                                            let val = unsafe { *(data_ptr as *const c_double) };
                                            if val.is_finite() && val >= 0.0 {
                                                val as u64
                                            } else {
                                                0
                                            }
                                        }
                                        _ => 0,
                                    }
                                };
                                if bps != last_sent_cache_speed {
                                    last_sent_cache_speed = bps;
                                    let _ = tx.send(MpvEventNotification::CacheSpeed(bps));
                                }
                                continue;
                            }
                            if data_ptr.is_null() {
                                continue;
                            }
                            match (userdata, fmt) {
                                (REPLY_TIME_POS, MPV_FORMAT_DOUBLE) => {
                                    let val = unsafe { *(data_ptr as *const c_double) };
                                    let _ = tx.send(MpvEventNotification::TimePos(val));
                                }
                                (REPLY_DURATION, MPV_FORMAT_DOUBLE) => {
                                    let val = unsafe { *(data_ptr as *const c_double) };
                                    let _ = tx.send(MpvEventNotification::Duration(val));
                                }
                                (REPLY_PAUSE, MPV_FORMAT_FLAG) => {
                                    let val = unsafe { *(data_ptr as *const c_int) != 0 };
                                    let _ = tx.send(MpvEventNotification::Pause(val));
                                }
                                (REPLY_SPEED, MPV_FORMAT_DOUBLE) => {
                                    let val = unsafe { *(data_ptr as *const c_double) };
                                    let _ = tx.send(MpvEventNotification::Speed(val));
                                }
                                (REPLY_PAUSED_FOR_CACHE, MPV_FORMAT_FLAG) => {
                                    let val = unsafe { *(data_ptr as *const c_int) != 0 };
                                    let _ = tx.send(MpvEventNotification::PausedForCache(val));
                                }
                                (REPLY_VOLUME, MPV_FORMAT_DOUBLE) => {
                                    let val = unsafe { *(data_ptr as *const c_double) };
                                    let _ = tx.send(MpvEventNotification::Volume(val));
                                }
                                (REPLY_MUTE, MPV_FORMAT_FLAG) => {
                                    let val = unsafe { *(data_ptr as *const c_int) != 0 };
                                    let _ = tx.send(MpvEventNotification::Mute(val));
                                }
                                (REPLY_CACHE_TIME, MPV_FORMAT_DOUBLE) => {
                                    let val = unsafe { *(data_ptr as *const c_double) };
                                    if val.is_finite() {
                                        let _ = tx.send(MpvEventNotification::CacheTime(val));
                                    }
                                }
                                (REPLY_CHAPTER_COUNT, _) => {
                                    let _ = tx.send(MpvEventNotification::ChaptersChanged);
                                }
                                _ => {}
                            }
                        }
                        other => {
                            debug!("忽略 libmpv 事件 id={other}");
                        }
                    }
                }
            })
            .map_err(|e| MpvError::LoadLibrary(format!("启动 mpv 事件线程失败: {e}")))?;

        Ok((
            Self {
                api,
                handle: SendHandle(handle),
                shutdown_flag,
                alive: RwLock::new(true),
                event_thread: Mutex::new(Some(event_thread)),
            },
            rx,
        ))
    }

    pub fn api_version(&self) -> u64 {
        self.api.api_version()
    }

    /// 设置 HTTP/SOCKS 代理地址（传 `None` 或空串时清空走直连）
    pub fn set_http_proxy(&self, proxy_url: Option<&str>) -> Result<(), MpvError> {
        let val = proxy_url.map(str::trim).unwrap_or("");
        self.set_property_string("http-proxy", val)
    }

    pub fn load_file(
        &self,
        path_or_url: &str,
        start_sec: f64,
        headers: &[(String, String)],
    ) -> Result<(), MpvError> {
        let _ = self.command(&["change-list", "http-header-fields", "clr", ""]);
        for (k, v) in headers {
            if k.eq_ignore_ascii_case("user-agent") {
                self.set_property_string("user-agent", v)?;
            } else {
                let pair = format!("{k}: {v}");
                self.command(&["change-list", "http-header-fields", "append", &pair])?;
            }
        }

        if start_sec > 0.1 {
            let opts = format!("start={start_sec:.3}");
            self.command(&["loadfile", path_or_url, "replace", "-1", &opts])?;
        } else {
            self.command(&["loadfile", path_or_url, "replace"])?;
        }
        Ok(())
    }

    pub fn set_paused(&self, paused: bool) -> Result<(), MpvError> {
        self.set_property_flag("pause", paused)
    }

    pub fn toggle_pause(&self) -> Result<(), MpvError> {
        self.command(&["cycle", "pause"])
    }

    pub fn seek_relative(&self, delta_sec: f64) -> Result<(), MpvError> {
        let s = format!("{delta_sec:.3}");
        self.command(&["seek", &s, "relative"])
    }

    pub fn seek_absolute(&self, pos_sec: f64) -> Result<(), MpvError> {
        let s = format!("{:.3}", pos_sec.max(0.0));
        self.command(&["seek", &s, "absolute"])
    }

    pub fn set_speed(&self, speed: f64) -> Result<(), MpvError> {
        let clamped = speed.clamp(0.25, 4.0);
        self.set_property_double("speed", clamped)
    }

    /// 设置音量百分比 `[0.0, 200.0]`
    pub fn set_volume(&self, vol: f64) -> Result<(), MpvError> {
        let clamped = vol.clamp(0.0, 200.0);
        self.set_property_double("volume", clamped)
    }

    /// 读取当前音量百分比
    pub fn get_volume(&self) -> Result<f64, MpvError> {
        self.get_property_double("volume")
    }

    /// 切换静音状态
    pub fn toggle_mute(&self) -> Result<(), MpvError> {
        self.command(&["cycle", "mute"])
    }

    /// 显式设置静音状态
    pub fn set_mute(&self, muted: bool) -> Result<(), MpvError> {
        self.set_property_flag("mute", muted)
    }

    pub fn get_speed(&self) -> Result<f64, MpvError> {
        self.get_property_double("speed")
    }

    pub fn get_paused(&self) -> Result<bool, MpvError> {
        self.get_property_flag("pause")
    }

    pub fn set_shaders(&self, shader_paths: &[PathBuf]) -> Result<(), MpvError> {
        let joined = join_shader_list(shader_paths);
        info!("切换 libmpv glsl-shaders: {} 个着色器", shader_paths.len());
        self.set_property_string("glsl-shaders", &joined)
    }

    /// 实时读取并解析 `track-list` JSON 数组
    pub fn get_tracks(&self) -> Result<Vec<MpvTrack>, MpvError> {
        let raw = self.get_property_string("track-list")?;
        if raw.trim().is_empty() {
            return Ok(Vec::new());
        }
        let parsed: Vec<RawMpvTrack> = serde_json::from_str(&raw).map_err(|e| MpvError::Api {
            code: -1,
            message: format!("解析 track-list JSON 失败: {e}"),
        })?;
        Ok(parsed
            .into_iter()
            .filter_map(|t| {
                let kind = match t.track_type.as_str() {
                    "video" => MpvTrackKind::Video,
                    "audio" => MpvTrackKind::Audio,
                    "sub" => MpvTrackKind::Sub,
                    _ => return None,
                };
                Some(MpvTrack {
                    id: t.id,
                    kind,
                    title: t.title,
                    lang: t.lang,
                    codec: t.codec,
                    selected: t.selected,
                    main_selection: t.main_selection,
                    external: t.external,
                    default: t.default,
                })
            })
            .collect())
    }

    /// 实时读取并解析 `chapter-list` JSON 数组
    pub fn get_chapters(&self) -> Result<Vec<MpvChapter>, MpvError> {
        let raw = self.get_property_string("chapter-list")?;
        if raw.trim().is_empty() {
            return Ok(Vec::new());
        }
        let parsed: Vec<RawMpvChapter> = serde_json::from_str(&raw).map_err(|e| MpvError::Api {
            code: -1,
            message: format!("解析 chapter-list JSON 失败: {e}"),
        })?;
        let mut chapters: Vec<MpvChapter> = parsed
            .into_iter()
            .enumerate()
            .filter_map(|(idx, ch)| {
                let time_sec = ch.time?;
                if !time_sec.is_finite() || time_sec < 0.0 {
                    return None;
                }
                let title = ch
                    .title
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| format!("Chapter {:02}", idx + 1));
                Some(MpvChapter { title, time_sec })
            })
            .collect();
        chapters.sort_by(|a, b| a.time_sec.partial_cmp(&b.time_sec).unwrap_or(std::cmp::Ordering::Equal));
        Ok(chapters)
    }

    /// 切换 libmpv 内置详细统计信息浮层（`stats.lua` 第 1 页，含文件/缓存/显示/视频/音频实时指标）
    pub fn toggle_stats_overlay(&self) -> Result<(), MpvError> {
        self.command(&["script-binding", "stats/display-page-1-toggle"])
    }

    /// 开关低质量视频解码（低配设备保流畅：`vd-lavc-fast` + 跳过非参考帧环路滤波）
    pub fn set_low_quality_decode(&self, enabled: bool) -> Result<(), MpvError> {
        if enabled {
            self.set_property_string("vd-lavc-fast", "yes")?;
            self.set_property_string("vd-lavc-skiploopfilter", "nonref")
        } else {
            self.set_property_string("vd-lavc-fast", "no")?;
            self.set_property_string("vd-lavc-skiploopfilter", "default")
        }
    }

    /// 开关强制输出立体声（解决双声道音箱播多声道影片丢声道/人声发虚）
    pub fn set_force_stereo(&self, enabled: bool) -> Result<(), MpvError> {
        let v = if enabled { "stereo" } else { "auto-safe" };
        self.set_property_string("audio-channels", v)
    }

    /// 开关强制拉伸图形字幕至缩放分辨率（修复 PGS/SUP 等蓝光图形字幕错位）
    pub fn set_stretch_image_subs(&self, enabled: bool) -> Result<(), MpvError> {
        let v = if enabled { "yes" } else { "no" };
        self.set_property_string("stretch-image-subs-to-screen", v)
    }

    /// 执行单行字符串形式的 mpv 命令（供用户自定义 `input.conf` 快捷键转发）
    pub fn command_string(&self, cmd: &str) -> Result<(), MpvError> {
        let alive = self.alive.read().map_err(|_| MpvError::Api {
            code: -1,
            message: "mpv 生命周期锁损坏".into(),
        })?;
        if !*alive || self.shutdown_flag.load(Ordering::SeqCst) {
            return Ok(());
        }
        let cstr = CString::new(cmd)?;
        let rc = unsafe { (self.api.command_string)(self.handle.0, cstr.as_ptr()) };
        self.api.check(rc)
    }

    /// 切换音轨（`None` 表示静音关闭音轨）
    pub fn set_audio_track(&self, id: Option<i64>) -> Result<(), MpvError> {
        let v = id.map(|n| n.to_string()).unwrap_or_else(|| "no".to_string());
        self.set_property_string("aid", &v)
    }

    /// 切换主字幕（`None` 表示关闭）
    pub fn set_primary_subtitle(&self, id: Option<i64>) -> Result<(), MpvError> {
        let v = id.map(|n| n.to_string()).unwrap_or_else(|| "no".to_string());
        self.set_property_string("sid", &v)
    }

    /// 切换副字幕 / 双字幕（`None` 表示关闭）
    pub fn set_secondary_subtitle(&self, id: Option<i64>) -> Result<(), MpvError> {
        let v = id.map(|n| n.to_string()).unwrap_or_else(|| "no".to_string());
        self.set_property_string("secondary-sid", &v)
    }

    /// 设置字幕延迟（秒，正数延后，负数提前）
    pub fn set_sub_delay(&self, sec: f64) -> Result<(), MpvError> {
        self.set_property_double("sub-delay", sec)
    }

    /// 设置音频延迟（秒）
    pub fn set_audio_delay(&self, sec: f64) -> Result<(), MpvError> {
        self.set_property_double("audio-delay", sec)
    }

    /// 设置字幕缩放倍率 `[0.4, 2.5]`
    pub fn set_sub_scale(&self, scale: f64) -> Result<(), MpvError> {
        self.set_property_double("sub-scale", scale.clamp(0.4, 2.5))
    }

    /// 设置字幕字体族（留空回退 `sans-serif`）
    pub fn set_sub_font(&self, family: &str) -> Result<(), MpvError> {
        let name = family.trim();
        let val = if name.is_empty() { "sans-serif" } else { name };
        self.set_property_string("sub-font", val)
    }

    /// 设置字幕字号 `[16, 100]`
    pub fn set_sub_font_size(&self, size: u32) -> Result<(), MpvError> {
        self.set_property_double("sub-font-size", size.clamp(16, 100) as f64)
    }

    /// 设置字幕垂直位置 `[0, 150]`（`100` 为底部默认位置）
    pub fn set_sub_pos(&self, pos: u32) -> Result<(), MpvError> {
        self.set_property_double("sub-pos", pos.clamp(0, 150) as f64)
    }

    /// 设置字幕描边粗细 `[0, 10]`
    pub fn set_sub_border_size(&self, size: u32) -> Result<(), MpvError> {
        self.set_property_double("sub-border-size", size.clamp(0, 10) as f64)
    }

    /// 设置字幕阴影偏移 `[0, 10]`
    pub fn set_sub_shadow_offset(&self, offset: u32) -> Result<(), MpvError> {
        self.set_property_double("sub-shadow-offset", offset.clamp(0, 10) as f64)
    }

    /// 设置字幕粗体开关
    pub fn set_sub_bold(&self, bold: bool) -> Result<(), MpvError> {
        self.set_property_string("sub-bold", if bold { "yes" } else { "no" })
    }

    /// 设置 `sub-ass-override` 模式（`No` / `Yes` / `Scale` / `Force` / `Strip`）
    pub fn set_sub_ass_override_mode(&self, mode: SubAssOverride) -> Result<(), MpvError> {
        self.set_property_string("sub-ass-override", mode.mpv_value())
    }

    /// 设置 ASS 特效保护（`true` 使用 `"no"` 保留原特效，`false` 使用 `"yes"` 覆写样式）
    pub fn set_sub_ass_override(&self, protect_ass: bool) -> Result<(), MpvError> {
        let mode = if protect_ass {
            SubAssOverride::No
        } else {
            SubAssOverride::Yes
        };
        self.set_sub_ass_override_mode(mode)
    }

    /// 一次性应用完整字幕样式预设
    pub fn apply_subtitle_style(&self, style: &SubtitleStylePreset) -> Result<(), MpvError> {
        let s = style.normalized();
        self.set_sub_font(&s.font_family)?;
        self.set_sub_font_size(s.font_size)?;
        self.set_sub_pos(s.pos)?;
        self.set_sub_border_size(s.border_size)?;
        self.set_sub_shadow_offset(s.shadow_offset)?;
        self.set_sub_scale(s.scale_factor())?;
        self.set_sub_bold(s.bold)?;
        self.set_sub_ass_override_mode(s.ass_override)
    }

    /// 实时切换硬件解码模式（如 `auto-safe` / `d3d11va` / `vulkan` / `no`）
    pub fn set_hwdec(&self, mode: &str) -> Result<(), MpvError> {
        self.set_property_string("hwdec", mode)
    }

    /// 实时切换 HDR 直通 / SDR 色调映射策略
    pub fn set_hdr_mode(&self, mode: HdrMode) -> Result<(), MpvError> {
        match mode {
            HdrMode::AutoPassthrough => {
                self.set_property_string("target-colorspace-hint", "yes")
            }
            HdrMode::ForceSdrToneMap => {
                self.set_property_string("target-colorspace-hint", "no")?;
                self.set_property_string("tone-mapping", "bt.2446a")?;
                self.set_property_string("hdr-compute-peak", "yes")
            }
        }
    }

    /// 实时切换视频缩放与宽高比模式
    pub fn set_scale_mode(&self, mode: VideoScaleMode) -> Result<(), MpvError> {
        match mode {
            VideoScaleMode::Fit => {
                self.set_property_string("keepaspect", "yes")?;
                self.set_property_double("panscan", 0.0)?;
                self.set_property_string("video-aspect-override", "-1")
            }
            VideoScaleMode::FillCrop => {
                self.set_property_string("keepaspect", "yes")?;
                self.set_property_double("panscan", 1.0)?;
                self.set_property_string("video-aspect-override", "-1")
            }
            VideoScaleMode::Stretch => {
                self.set_property_string("keepaspect", "no")?;
                self.set_property_double("panscan", 0.0)?;
                self.set_property_string("video-aspect-override", "-1")
            }
            VideoScaleMode::Ratio16x9 => {
                self.set_property_string("keepaspect", "yes")?;
                self.set_property_double("panscan", 0.0)?;
                self.set_property_string("video-aspect-override", "16:9")
            }
            VideoScaleMode::Ratio4x3 => {
                self.set_property_string("keepaspect", "yes")?;
                self.set_property_double("panscan", 0.0)?;
                self.set_property_string("video-aspect-override", "4:3")
            }
            VideoScaleMode::Ratio21x9 => {
                self.set_property_string("keepaspect", "yes")?;
                self.set_property_double("panscan", 0.0)?;
                self.set_property_string("video-aspect-override", "21:9")
            }
        }
    }

    /// 应用双阈值解复用缓存与磁盘缓存策略（方案 A：支持预加载自动临时写盘）
    pub fn apply_cache_config(
        &self,
        max_mb: u64,
        max_secs: u64,
        enable_disk_cache: bool,
        disk_cache_dir: Option<&Path>,
    ) -> Result<(), MpvError> {
        let total = max_mb.clamp(50, 4096);
        let back = (total / 4).max(32);
        let secs = max_secs.clamp(10, 3600);
        self.set_property_string("demuxer-max-bytes", &format!("{total}MiB"))?;
        self.set_property_string("demuxer-max-back-bytes", &format!("{back}MiB"))?;
        self.set_property_string("cache-secs", &secs.to_string())?;
        self.set_property_string("prefetch-playlist", "yes")?;
        if enable_disk_cache && let Some(dir) = disk_cache_dir {
            let _ = std::fs::create_dir_all(dir);
            self.set_property_string("demuxer-cache-dir", &dir.to_string_lossy())?;
            self.set_property_string("cache-on-disk", "yes")?;
        } else {
            self.set_property_string("cache-on-disk", "no")?;
        }
        Ok(())
    }

    /// 设置解复用缓存上限（MB）
    #[allow(dead_code)]
    pub fn set_cache_budget_mb(&self, mb: u64) -> Result<(), MpvError> {
        let total = mb.clamp(64, 8192);
        let back = (total / 4).max(32);
        self.set_property_string("demuxer-max-bytes", &format!("{total}MiB"))?;
        self.set_property_string("demuxer-max-back-bytes", &format!("{back}MiB"))
    }

    /// 一键无损截图保存至指定 PNG 路径
    pub fn take_screenshot(&self, path: &Path, include_subtitles: bool) -> Result<(), MpvError> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let flag = if include_subtitles {
            "subtitles"
        } else {
            "video"
        };
        let path_str = path.to_string_lossy();
        self.command(&["screenshot-to-file", &path_str, flag])
    }

    /// 挂载外挂字幕（支持临时切换独立的 HTTP Headers，兼容飞牛影视等独立鉴权域字幕）
    pub fn add_external_subtitle(
        &self,
        url: &str,
        title: Option<&str>,
        headers: &[(String, String)],
    ) -> Result<(), MpvError> {
        let prev_headers = self.get_property_string("http-header-fields").unwrap_or_default();
        if !headers.is_empty() {
            let joined = headers
                .iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect::<Vec<_>>()
                .join(",");
            let _ = self.set_property_string("http-header-fields", &joined);
        }

        let res = if let Some(t) = title
            && !t.trim().is_empty()
        {
            self.command(&["sub-add", url, "auto", t])
        } else {
            self.command(&["sub-add", url, "auto"])
        };

        // 无论挂载结果如何，立即恢复视频请求的 HTTP Headers
        let _ = self.set_property_string("http-header-fields", &prev_headers);
        res
    }

    fn guard_alive(&self) -> Result<std::sync::RwLockReadGuard<'_, bool>, MpvError> {
        if self.shutdown_flag.load(Ordering::Acquire) {
            return Err(MpvError::Api {
                code: -1,
                message: "mpv 已关闭".to_string(),
            });
        }
        let guard = self.alive.read().map_err(|_| MpvError::Api {
            code: -1,
            message: "mpv 生命周期锁异常".to_string(),
        })?;
        if !*guard {
            return Err(MpvError::Api {
                code: -1,
                message: "mpv 已关闭".to_string(),
            });
        }
        Ok(guard)
    }

    pub fn set_property_string(&self, name: &str, value: &str) -> Result<(), MpvError> {
        let _alive = self.guard_alive()?;
        let k = CString::new(name)?;
        let v = CString::new(value)?;
        let rc = unsafe { (self.api.set_property_string)(self.handle.0, k.as_ptr(), v.as_ptr()) };
        self.api.check(rc)
    }

    pub fn get_property_string(&self, name: &str) -> Result<String, MpvError> {
        let _alive = self.guard_alive()?;
        let k = CString::new(name)?;
        let ptr = unsafe { (self.api.get_property_string)(self.handle.0, k.as_ptr()) };
        if ptr.is_null() {
            return Ok(String::new());
        }
        let s = unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() };
        unsafe { (self.api.free)(ptr.cast::<c_void>()) };
        Ok(s)
    }

    pub fn set_property_flag(&self, name: &str, value: bool) -> Result<(), MpvError> {
        let _alive = self.guard_alive()?;
        let k = CString::new(name)?;
        let mut v: c_int = if value { 1 } else { 0 };
        let rc = unsafe {
            (self.api.set_property)(
                self.handle.0,
                k.as_ptr(),
                MPV_FORMAT_FLAG,
                (&mut v as *mut c_int).cast::<c_void>(),
            )
        };
        self.api.check(rc)
    }

    pub fn get_property_flag(&self, name: &str) -> Result<bool, MpvError> {
        let _alive = self.guard_alive()?;
        let k = CString::new(name)?;
        let mut v: c_int = 0;
        let rc = unsafe {
            (self.api.get_property)(
                self.handle.0,
                k.as_ptr(),
                MPV_FORMAT_FLAG,
                (&mut v as *mut c_int).cast::<c_void>(),
            )
        };
        self.api.check(rc)?;
        Ok(v != 0)
    }

    pub fn set_property_double(&self, name: &str, value: f64) -> Result<(), MpvError> {
        let _alive = self.guard_alive()?;
        let k = CString::new(name)?;
        let mut v: c_double = value;
        let rc = unsafe {
            (self.api.set_property)(
                self.handle.0,
                k.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut v as *mut c_double).cast::<c_void>(),
            )
        };
        self.api.check(rc)
    }

    pub fn get_property_double(&self, name: &str) -> Result<f64, MpvError> {
        let _alive = self.guard_alive()?;
        let k = CString::new(name)?;
        let mut v: c_double = 0.0;
        let rc = unsafe {
            (self.api.get_property)(
                self.handle.0,
                k.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut v as *mut c_double).cast::<c_void>(),
            )
        };
        self.api.check(rc)?;
        Ok(v)
    }

    pub fn command(&self, args: &[&str]) -> Result<(), MpvError> {
        let _alive = self.guard_alive()?;
        let cstrings: Vec<CString> = args
            .iter()
            .map(|a| CString::new(*a))
            .collect::<Result<_, _>>()?;
        let mut ptrs: Vec<*const c_char> = cstrings.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        let rc = unsafe { (self.api.command)(self.handle.0, ptrs.as_ptr()) };
        self.api.check(rc)
    }

    pub fn shutdown(&self) {
        if self.shutdown_flag.swap(true, Ordering::SeqCst) {
            return;
        }
        unsafe { (self.api.wakeup)(self.handle.0) };
        if let Ok(mut guard) = self.event_thread.lock()
            && let Some(jh) = guard.take()
            && let Err(e) = jh.join()
        {
            warn!("等待 mpv 事件线程退出异常: {e:?}");
        }
        // 等待所有在途 FFI 读锁退出后再销毁 mpv_handle，杜绝并发 UAF/死锁
        if let Ok(mut alive) = self.alive.write() {
            *alive = false;
        }
        unsafe { (self.api.terminate_destroy)(self.handle.0) };
    }
}

impl Drop for MpvPlayer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn observe_prop(
    api: &LibMpv,
    handle: *mut MpvHandle,
    userdata: u64,
    name: &str,
    format: c_int,
) -> Result<(), MpvError> {
    let k = CString::new(name)?;
    let rc = unsafe { (api.observe_property)(handle, userdata, k.as_ptr(), format) };
    api.check(rc)
}

fn join_shader_list(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        // Windows 下 mpv glsl-shaders 使用分号 `;` 分隔
        .join(";")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_libmpv_and_check_api_version() {
        let dll = find_libmpv_dll(None).expect("runtime/libmpv-2.dll should be found");
        let api = LibMpv::load_from_path(&dll).expect("load libmpv-2.dll failed");
        let ver = api.api_version();
        println!("Loaded {} | API version = {}.{}", dll.display(), ver >> 16, ver & 0xFFFF);
        assert!(ver > 0, "API version should be > 0");
    }

    #[test]
    fn headless_mpv_lifecycle_and_properties() {
        let config = MpvConfig::default(); // wid: None -> vo=null, ao=null
        let (player, _rx) = MpvPlayer::new(config).expect("init headless mpv failed");
        assert!(player.api_version() > 0);

        player.set_speed(1.75).expect("set speed failed");
        let spd = player.get_speed().expect("get speed failed");
        assert!((spd - 1.75).abs() < 0.01, "expected 1.75, got {spd}");

        player.set_paused(true).expect("set pause=true failed");
        assert!(player.get_paused().expect("get pause failed"));

        player.set_paused(false).expect("set pause=false failed");
        assert!(!player.get_paused().expect("get pause failed"));

        let tracks = player.get_tracks().expect("get_tracks failed");
        assert!(tracks.is_empty(), "expected no tracks in idle headless mpv");
        player.set_sub_delay(0.5).expect("set_sub_delay failed");
        player.set_sub_scale(1.2).expect("set_sub_scale failed");
        player
            .set_sub_ass_override(true)
            .expect("set_sub_ass_override failed");
        player.set_hwdec("auto-safe").expect("set_hwdec failed");
        player
            .set_hdr_mode(HdrMode::ForceSdrToneMap)
            .expect("set_hdr_mode failed");
        for &mode in VideoScaleMode::ALL {
            player.set_scale_mode(mode).expect("set_scale_mode failed");
        }
        let custom_style = SubtitleStylePreset {
            font_family: "Microsoft YaHei".into(),
            font_size: 48,
            pos: 92,
            border_size: 4,
            shadow_offset: 2,
            scale_pct: 120,
            bold: true,
            ass_override: SubAssOverride::Force,
        };
        player
            .apply_subtitle_style(&custom_style)
            .expect("apply_subtitle_style failed");
        assert!(
            (player.get_property_double("sub-font-size").unwrap() - 48.0).abs() < 0.01,
            "sub-font-size mismatch"
        );
        assert!(
            (player.get_property_double("sub-pos").unwrap() - 92.0).abs() < 0.01,
            "sub-pos mismatch"
        );
        assert!(
            (player.get_property_double("sub-border-size").unwrap() - 4.0).abs() < 0.01,
            "sub-border-size mismatch"
        );
        assert!(
            (player.get_property_double("sub-shadow-offset").unwrap() - 2.0).abs() < 0.01,
            "sub-shadow-offset mismatch"
        );
        assert!(
            (player.get_property_double("sub-scale").unwrap() - 1.2).abs() < 0.01,
            "sub-scale mismatch"
        );
        assert_eq!(
            player.get_property_string("sub-bold").unwrap(),
            "yes"
        );
        assert_eq!(
            player.get_property_string("sub-ass-override").unwrap(),
            "force"
        );
        for &mode in SubAssOverride::ALL {
            player
                .set_sub_ass_override_mode(mode)
                .expect("set_sub_ass_override_mode failed");
            assert_eq!(
                player.get_property_string("sub-ass-override").unwrap(),
                mode.mpv_value()
            );
        }
        player
            .toggle_stats_overlay()
            .expect("toggle_stats_overlay open failed");
        player
            .toggle_stats_overlay()
            .expect("toggle_stats_overlay close failed");
        player
            .set_low_quality_decode(true)
            .expect("set_low_quality_decode failed");
        player
            .set_low_quality_decode(false)
            .expect("set_low_quality_decode reset failed");
        player
            .set_force_stereo(true)
            .expect("set_force_stereo failed");
        player
            .set_force_stereo(false)
            .expect("set_force_stereo reset failed");
        player
            .set_stretch_image_subs(true)
            .expect("set_stretch_image_subs failed");
        player
            .set_stretch_image_subs(false)
            .expect("set_stretch_image_subs reset failed");
        player.set_volume(200.0).expect("set_volume 200 failed");
        let vol = player.get_volume().expect("get_volume failed");
        assert!((vol - 200.0).abs() < 0.01, "expected 200.0, got {vol}");
        player.set_volume(250.0).expect("set_volume clamp failed");
        let vol_clamped = player.get_volume().expect("get_volume clamped failed");
        assert!(
            (vol_clamped - 200.0).abs() < 0.01,
            "expected clamped 200.0, got {vol_clamped}"
        );

        player
            .command_string("set speed 1.25")
            .expect("command_string failed");

        player.shutdown();
    }

    #[test]
    fn video_scale_mode_variants_and_labels() {
        assert_eq!(VideoScaleMode::default(), VideoScaleMode::Fit);
        assert_eq!(VideoScaleMode::ALL.len(), 6);
        assert_eq!(VideoScaleMode::Fit.display_name(), "适应窗口");
        assert_eq!(VideoScaleMode::FillCrop.display_name(), "填充裁切");
        assert_eq!(VideoScaleMode::Stretch.display_name(), "拉伸铺满");
        assert_eq!(VideoScaleMode::Ratio16x9.display_name(), "16:9");
        assert_eq!(VideoScaleMode::Ratio4x3.display_name(), "4:3");
        assert_eq!(VideoScaleMode::Ratio21x9.display_name(), "21:9");
    }
}
