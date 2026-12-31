use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static RESOLVED_APP_DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// 根据可执行文件路径推导绿色便携目录候选路径：
/// - 若处于 Cargo 构建输出目录（祖先含 `target` 且其上层存在 `Cargo.toml`），
///   落至工作区根目录下的 `data\`，避免 `cargo clean` 误删开发配置与缓存；
/// - 否则（正常安装或绿色解压目录），落至可执行文件同级的 `data\`。
pub fn resolve_portable_candidate(exe_path: &Path) -> Option<PathBuf> {
    let exe_dir = exe_path.parent()?;
    for ancestor in exe_dir.ancestors() {
        if ancestor
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("target"))
            && let Some(workspace_root) = ancestor.parent()
            && workspace_root.join("Cargo.toml").is_file()
        {
            return Some(workspace_root.join("data"));
        }
    }
    Some(exe_dir.join("data"))
}

/// 探测指定目录是否可创建且可写入（仅用于只读安装路径如 Program Files 回退判定）
fn is_dir_writable(dir: &Path) -> bool {
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".beaver_probe_{}", std::process::id()));
    match fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// 旧版默认系统目录 `%LOCALAPPDATA%\Beaver`（用于只读回退及首次无感迁移旧库）
pub fn legacy_localappdata_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Beaver"))
}

/// 解析应用数据根目录（优先便携目录，不可写时自动回退至 `%LOCALAPPDATA%\Beaver`）
pub fn resolve_app_data_dir_from_exe(exe_path: Option<&Path>) -> PathBuf {
    if let Some(exe) = exe_path
        && let Some(candidate) = resolve_portable_candidate(exe)
        && is_dir_writable(&candidate)
    {
        return candidate;
    }
    legacy_localappdata_dir().unwrap_or_else(|| PathBuf::from(".beaver"))
}

/// 获取进程级缓存的统一应用数据根目录
pub fn app_data_dir() -> PathBuf {
    RESOLVED_APP_DATA_DIR
        .get_or_init(|| {
            let exe = std::env::current_exe().ok();
            resolve_app_data_dir_from_exe(exe.as_deref())
        })
        .clone()
}

/// 统一 SQLite 数据库路径：`<data>\beaver.db`
pub fn db_path() -> PathBuf {
    app_data_dir().join("beaver.db")
}

/// 统一海报封面磁盘缓存目录：`<data>\cache\images`
pub fn image_cache_dir() -> PathBuf {
    app_data_dir().join("cache").join("images")
}

/// 统一接口数据磁盘缓存目录：`<data>\cache\data`
pub fn data_cache_dir() -> PathBuf {
    app_data_dir().join("cache").join("data")
}

/// 统一 `libmpv` 流式播放磁盘缓存目录：`<data>\cache\mpv`
pub fn player_cache_dir() -> PathBuf {
    app_data_dir().join("cache").join("mpv")
}

/// 统一设置快照备份目录：`<data>\backups`
pub fn backup_dir() -> PathBuf {
    app_data_dir().join("backups")
}

/// 统一播放器无损截图目录：`<data>\screenshots`
pub fn screenshots_dir() -> PathBuf {
    app_data_dir().join("screenshots")
}

/// 统一在线字幕下载缓存目录：`<data>\cache\subtitles`
pub fn subtitles_cache_dir() -> PathBuf {
    app_data_dir().join("cache").join("subtitles")
}

/// 统一外调播放器 Lua 脚本释放目录：`<data>\scripts`
pub fn scripts_dir() -> PathBuf {
    app_data_dir().join("scripts")
}

/// 统一本地崩溃转储与 Panic 日志目录：`<data>\crashes`
pub fn crashes_dir() -> PathBuf {
    app_data_dir().join("crashes")
}

/// 统一运行日志目录：`<data>\logs`
pub fn logs_dir() -> PathBuf {
    app_data_dir().join("logs")
}

/// 统一 `libmpv` 自定义配置目录：`<data>\mpv`（自动创建）
pub fn mpv_config_dir() -> PathBuf {
    let dir = app_data_dir().join("mpv");
    let _ = fs::create_dir_all(&dir);
    dir
}

/// 自定义 `mpv.conf` 路径：`<data>\mpv\mpv.conf`
pub fn mpv_conf_path() -> PathBuf {
    mpv_config_dir().join("mpv.conf")
}

/// 自定义 `input.conf` 路径：`<data>\mpv\input.conf`
pub fn mpv_input_conf_path() -> PathBuf {
    mpv_config_dir().join("input.conf")
}

/// 播放器运行日志目录：`<data>\mpv\logs`（自动创建）
pub fn mpv_logs_dir() -> PathBuf {
    let dir = mpv_config_dir().join("logs");
    let _ = fs::create_dir_all(&dir);
    dir
}

/// 安装全局 Panic 捕获钩子，将崩溃详情落盘至 `<data>\crashes\`（纯本地无商业上报）
pub fn install_panic_hook(bin_name: &'static str) {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let dir = crashes_dir();
        if fs::create_dir_all(&dir).is_ok() {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let file = dir.join(format!("panic_{bin_name}_{ts}.log"));
            let location = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "unknown".to_string());
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "non-string panic payload".to_string()
            };
            let report = format!(
                "binary: {bin_name}\ntimestamp_unix: {ts}\nos: {}\narch: {}\nlocation: {location}\nmessage: {payload}\n",
                std::env::consts::OS,
                std::env::consts::ARCH
            );
            let _ = fs::write(&file, report);
        }
        default_hook(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn portable_candidate_uses_exe_dir_data_when_installed() {
        let exe = PathBuf::from(r"D:\Apps\Beaver\beaver-app.exe");
        assert_eq!(
            resolve_portable_candidate(&exe),
            Some(PathBuf::from(r"D:\Apps\Beaver\data"))
        );
    }

    #[test]
    fn portable_candidate_uses_workspace_root_data_in_cargo_target() {
        let tmp = std::env::temp_dir().join(format!("beaver_ws_test_{}", Uuid::new_v4()));
        let dbg = tmp.join("target").join("debug");
        fs::create_dir_all(&dbg).unwrap();
        fs::write(tmp.join("Cargo.toml"), "[workspace]\n").unwrap();

        let exe = dbg.join("beaver-app.exe");
        assert_eq!(resolve_portable_candidate(&exe), Some(tmp.join("data")));

        let resolved = resolve_app_data_dir_from_exe(Some(&exe));
        assert_eq!(resolved, tmp.join("data"));
        assert!(resolved.is_dir());

        let _ = fs::remove_dir_all(&tmp);
    }
}
