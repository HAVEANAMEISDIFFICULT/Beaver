use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

use beaver_core::{MediaItem, PlaybackInfo, ProgressReport};
use beaver_net::LocalHeaderProxy;
use beaver_provider::{MediaProvider, RoutedProvider};
use beaver_storage::HistoryStore;
use beaver_sync::{ScrobbleAction, ScrobbleEvent, SyncService};
use serde::Deserialize;
use tracing::info;

const LUA_REPORTER: &str = include_str!("../../../assets/scripts/beaver_external_reporter.lua");
const LUA_FNOS_SUBS: &str = include_str!("../../../assets/scripts/beaver_fnos_subtitles.lua");

/// 确保内置外调 Lua 脚本已释放至便携目录 `<data>\scripts\`
pub fn ensure_lua_scripts() -> std::io::Result<(PathBuf, PathBuf)> {
    let dir = beaver_core::scripts_dir();
    fs::create_dir_all(&dir)?;
    let reporter = dir.join("beaver_external_reporter.lua");
    let fnos_subs = dir.join("beaver_fnos_subtitles.lua");
    fs::write(&reporter, LUA_REPORTER)?;
    fs::write(&fnos_subs, LUA_FNOS_SUBS)?;
    Ok((reporter, fnos_subs))
}

fn find_in_path(exe_name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(exe_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// 探测外部 MPV 可执行文件
pub fn detect_mpv_exe(custom: &str) -> Option<PathBuf> {
    let trimmed = custom.trim();
    if !trimmed.is_empty() {
        let p = PathBuf::from(trimmed);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(p) = find_in_path("mpv.exe") {
        return Some(p);
    }
    for candidate in [
        r"C:\Program Files\mpv\mpv.exe",
        r"C:\Program Files (x86)\mpv\mpv.exe",
        r"C:\mpv\mpv.exe",
    ] {
        let p = Path::new(candidate);
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    None
}

/// 探测外部 PotPlayer 可执行文件
pub fn detect_potplayer_exe(custom: &str) -> Option<PathBuf> {
    let trimmed = custom.trim();
    if !trimmed.is_empty() {
        let p = PathBuf::from(trimmed);
        if p.is_file() {
            return Some(p);
        }
    }
    for name in ["PotPlayerMini64.exe", "PotPlayer64.exe", "PotPlayerMini.exe"] {
        if let Some(p) = find_in_path(name) {
            return Some(p);
        }
    }
    for candidate in [
        r"C:\Program Files\DAUM\PotPlayer\PotPlayerMini64.exe",
        r"C:\Program Files\DAUM\PotPlayer\PotPlayer64.exe",
        r"C:\Program Files (x86)\DAUM\PotPlayer\PotPlayerMini.exe",
    ] {
        let p = Path::new(candidate);
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    None
}

#[derive(Debug, Deserialize)]
struct ExternalMpvEvent {
    #[serde(default)]
    event: String,
    #[serde(default)]
    position: f64,
    #[serde(default)]
    duration: f64,
    #[serde(default)]
    paused: bool,
}

pub struct ExternalLaunchCtx {
    pub item: MediaItem,
    pub info: PlaybackInfo,
    pub title: String,
    pub resume_sec: f64,
    pub history: HistoryStore,
    pub providers: Arc<Mutex<HashMap<String, Arc<RoutedProvider>>>>,
    pub sync_service: SyncService,
    pub sync_enabled: bool,
    pub sync_threshold_pct: u8,
    pub runtime: tokio::runtime::Handle,
}

/// 启动外部 MPV，挂载进度回传 Lua 与独立 Header 字幕脚本并实时回传进度
pub fn launch_external_mpv(exe: &Path, ctx: ExternalLaunchCtx) -> Result<(), String> {
    let (reporter_lua, fnos_lua) =
        ensure_lua_scripts().map_err(|e| format!("释放 Lua 脚本失败: {e}"))?;

    let mut cmd = Command::new(exe);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.arg(&ctx.info.media_url)
        .arg(format!("--force-media-title={}", ctx.title))
        .arg(format!("--script={}", reporter_lua.display()))
        .arg(format!("--script={}", fnos_lua.display()))
        .arg("--msg-level=all=info")
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    if ctx.resume_sec > 1.0 {
        cmd.arg(format!("--start={:.1}", ctx.resume_sec));
    }
    if !ctx.info.http_headers.is_empty() {
        let joined = ctx
            .info
            .http_headers
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join(",");
        cmd.arg(format!("--http-header-fields={joined}"));
    }

    if !ctx.info.external_subtitles.is_empty() {
        let subs_file = beaver_core::scripts_dir().join("last_external_subs.json");
        if let Ok(json) = serde_json::to_string(&ctx.info.external_subtitles)
            && fs::write(&subs_file, json).is_ok()
        {
            cmd.arg(format!(
                "--script-opts=beaver_fnos-beaver_subs_file={}",
                subs_file.to_string_lossy().replace('\\', "/")
            ));
        }
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动外部 MPV 失败 ({}): {e}", exe.display()))?;
    let stdout = child.stdout.take();
    info!("已拉起外部 MPV: {} ({})", exe.display(), ctx.title);

    thread::Builder::new()
        .name("beaver-ext-mpv".into())
        .spawn(move || {
            if let Some(out) = stdout {
                let reader = BufReader::new(out);
                for line in reader.lines().map_while(Result::ok) {
                    let Some(json_part) = line.strip_prefix("BEAVER_MPV_EVENT:") else {
                        continue;
                    };
                    let Ok(ev) = serde_json::from_str::<ExternalMpvEvent>(json_part) else {
                        continue;
                    };
                    let is_stopped = ev.event == "stop";
                    let _ = ctx.history.upsert_progress(
                        &ctx.item.server_id,
                        &ctx.item.id,
                        ctx.item.series_id.as_deref(),
                        &ctx.title,
                        ev.position,
                        ev.duration,
                    );
                    if let Some(provider) = ctx
                        .providers
                        .lock()
                        .ok()
                        .and_then(|m| m.get(&ctx.item.server_id).cloned())
                    {
                        let report = ProgressReport {
                            item_id: ctx.item.id.clone(),
                            media_source_id: ctx.info.media_source_id.clone(),
                            position_sec: ev.position,
                            duration_sec: ev.duration,
                            paused: ev.paused,
                            is_stopped,
                        };
                        ctx.runtime.spawn(async move {
                            let _ = provider.report_progress(&report).await;
                        });
                    }
                    if ctx.sync_enabled {
                        let action = match ev.event.as_str() {
                            "start" | "resume" => Some(ScrobbleAction::Start),
                            "pause" => Some(ScrobbleAction::Pause),
                            "stop" => Some(ScrobbleAction::Stop),
                            _ => None,
                        };
                        if let Some(act) = action {
                            let pct = if ev.duration > 1.0 {
                                (ev.position / ev.duration) * 100.0
                            } else {
                                0.0
                            };
                            let sev = ScrobbleEvent {
                                title: ctx
                                    .item
                                    .series_name
                                    .clone()
                                    .unwrap_or_else(|| ctx.item.title.clone()),
                                kind: ctx.item.kind,
                                year: ctx.item.year,
                                tmdb_id: ctx.item.tmdb_id.clone(),
                                imdb_id: ctx.item.imdb_id.clone(),
                                season: ctx.item.season_number,
                                episode: ctx.item.episode_number,
                                progress_pct: pct,
                                action: act,
                            };
                            let sync = ctx.sync_service.clone();
                            let th = ctx.sync_threshold_pct;
                            ctx.runtime.spawn(async move {
                                let _ = sync.scrobble_all(&sev, th).await;
                            });
                        }
                    }
                }
            }
            let _ = child.wait();
        })
        .map_err(|e| format!("启动外部 MPV 监控线程失败: {e}"))?;

    Ok(())
}

/// 启动外部 PotPlayer，自动通过 `LocalHeaderProxy` 补齐自定义 Header 与外挂字幕 Header
pub fn launch_external_potplayer(
    exe: &Path,
    proxy: Option<&LocalHeaderProxy>,
    info: &PlaybackInfo,
    resume_sec: f64,
) -> Result<(), String> {
    let media_url = if !info.http_headers.is_empty()
        && let Some(px) = proxy
    {
        px.register_target(info.media_url.clone(), info.http_headers.clone())
    } else {
        info.media_url.clone()
    };

    let mut cmd = Command::new(exe);
    cmd.arg(&media_url).arg("/current");

    if resume_sec > 1.0 {
        let total = resume_sec as u64;
        let h = total / 3600;
        let m = (total % 3600) / 60;
        let s = total % 60;
        cmd.arg(format!("/seek={h:02}:{m:02}:{s:02}"));
    }

    if let Some(sub) = info.external_subtitles.first() {
        let sub_url = if !sub.http_headers.is_empty()
            && let Some(px) = proxy
        {
            px.register_target(sub.url.clone(), sub.http_headers.clone())
        } else {
            sub.url.clone()
        };
        cmd.arg(format!("/sub={sub_url}"));
    }

    cmd.spawn()
        .map_err(|e| format!("启动 PotPlayer 失败 ({}): {e}", exe.display()))?;
    info!("已拉起 PotPlayer: {}", exe.display());
    Ok(())
}
