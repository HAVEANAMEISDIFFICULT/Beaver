use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use beaver_storage::{Database, SettingsStore};
use chrono::Local;
use clap::Parser;
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Parser)]
#[command(name = "beaver-crash", about = "Beaver 本地脱敏崩溃诊断包导出工具（零商业上报）")]
struct Args {
    /// 输出 ZIP 诊断包路径
    #[arg(long)]
    output: Option<PathBuf>,
    /// 应用数据目录（默认使用 Beaver 便携目录）
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// 以 JSON 格式输出诊断摘要
    #[arg(long, default_value_t = false)]
    json: bool,
}

#[derive(Debug, Serialize)]
struct CrashReport {
    app_version: &'static str,
    generated_at: String,
    os: &'static str,
    arch: &'static str,
    data_dir: String,
    sqlite_bytes: u64,
    image_cache_bytes: u64,
    player_cache_bytes: u64,
    screenshots_bytes: u64,
    included_logs: Vec<String>,
}

#[derive(Debug, Serialize)]
struct OutputSummary {
    ok: bool,
    output_zip: String,
    size_bytes: u64,
    included_files: usize,
}

/// 标准 IEEE 802.3 CRC-32（ZIP 格式校验）
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// 轻量纯 Rust 标准 Store-method ZIP 打包器（Windows 资源管理器原生可解压）
fn write_store_zip(path: &Path, entries: &[(String, Vec<u8>)]) -> std::io::Result<u64> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut buf = Vec::new();
    let mut central = Vec::new();

    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let size = data.len() as u32;
        let local_offset = buf.len() as u32;

        // Local file header
        buf.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        buf.extend_from_slice(&20u16.to_le_bytes()); // version needed
        buf.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 filename flag
        buf.extend_from_slice(&0u16.to_le_bytes()); // method: store
        buf.extend_from_slice(&0u16.to_le_bytes()); // mod time
        buf.extend_from_slice(&0u16.to_le_bytes()); // mod date
        buf.extend_from_slice(&crc.to_le_bytes());
        buf.extend_from_slice(&size.to_le_bytes());
        buf.extend_from_slice(&size.to_le_bytes());
        buf.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes()); // extra len
        buf.extend_from_slice(name_bytes);
        buf.extend_from_slice(data);

        // Central directory header
        central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        central.extend_from_slice(&0u16.to_le_bytes()); // method: store
        central.extend_from_slice(&0u16.to_le_bytes()); // mod time
        central.extend_from_slice(&0u16.to_le_bytes()); // mod date
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&local_offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }

    let cd_offset = buf.len() as u32;
    let cd_size = central.len() as u32;
    let count = entries.len() as u16;
    buf.extend_from_slice(&central);

    // End of central directory record
    buf.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes()); // disk num
    buf.extend_from_slice(&0u16.to_le_bytes()); // cd disk num
    buf.extend_from_slice(&count.to_le_bytes());
    buf.extend_from_slice(&count.to_le_bytes());
    buf.extend_from_slice(&cd_size.to_le_bytes());
    buf.extend_from_slice(&cd_offset.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes()); // comment len

    let mut file = fs::File::create(path)?;
    file.write_all(&buf)?;
    Ok(buf.len() as u64)
}

fn dir_size_bytes(dir: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(dir) else {
        return 0;
    };
    let mut sum = 0u64;
    for entry in rd.flatten() {
        let p = entry.path();
        if let Ok(m) = entry.metadata() {
            if m.is_dir() {
                sum += dir_size_bytes(&p);
            } else if m.is_file() {
                sum += m.len();
            }
        }
    }
    sum
}

/// 对设置 JSON 中的潜在隐私/凭证地址字段进行严格脱敏
fn redact_settings_json(mut val: Value) -> Value {
    const SENSITIVE_KEYS: &[&str] = &[
        "webdav_url",
        "webdav_username",
        "custom_danmu_api_url",
        "dandanplay_app_id",
        "daily_recommend_filters",
        "danmaku_block_keywords",
    ];
    if let Some(obj) = val.as_object_mut() {
        for key in SENSITIVE_KEYS {
            if let Some(v) = obj.get_mut(*key)
                && v.as_str().is_some_and(|s| !s.is_empty())
            {
                *v = Value::String("[REDACTED]".to_string());
            }
        }
    }
    val
}

fn collect_recent_logs(data_dir: &Path, limit: usize) -> Vec<(String, Vec<u8>)> {
    let mut candidates: Vec<(SystemTime, PathBuf, String)> = Vec::new();
    for folder in ["crashes", "logs"] {
        let dir = data_dir.join(folder);
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("log"))
                && let Ok(meta) = entry.metadata()
            {
                let name = p
                    .file_name()
                    .map(|n| format!("{folder}/{}", n.to_string_lossy()))
                    .unwrap_or_default();
                let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                candidates.push((mtime, p, name));
            }
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    candidates
        .into_iter()
        .take(limit)
        .filter_map(|(_, path, name)| fs::read(path).ok().map(|bytes| (name, bytes)))
        .collect()
}

fn build_diagnostic_zip(data_dir: &Path, output_zip: &Path) -> std::io::Result<OutputSummary> {
    let db_file = data_dir.join("beaver.db");
    let sqlite_bytes = fs::metadata(&db_file).map(|m| m.len()).unwrap_or(0);
    let image_cache_bytes = dir_size_bytes(&data_dir.join("cache").join("images"));
    let player_cache_bytes = dir_size_bytes(&data_dir.join("cache").join("mpv"));
    let screenshots_bytes = dir_size_bytes(&data_dir.join("screenshots"));

    let recent_logs = collect_recent_logs(data_dir, 5);
    let included_logs: Vec<String> = recent_logs.iter().map(|(n, _)| n.clone()).collect();

    let report = CrashReport {
        app_version: env!("CARGO_PKG_VERSION"),
        generated_at: Local::now().to_rfc3339(),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        data_dir: data_dir.to_string_lossy().into_owned(),
        sqlite_bytes,
        image_cache_bytes,
        player_cache_bytes,
        screenshots_bytes,
        included_logs,
    };

    let mut entries: Vec<(String, Vec<u8>)> = vec![(
        "report.json".to_string(),
        serde_json::to_vec_pretty(&report).unwrap_or_default(),
    )];

    // 仅读取脱敏后的 app_settings_v1，绝不触碰 servers / sync_accounts 等凭证表
    if db_file.is_file()
        && let Ok(db) = Database::open(&db_file)
    {
        let settings_store = SettingsStore::new(db);
        if let Ok(Some(raw)) = settings_store.get_json::<Value>("app_settings_v1") {
            let redacted = redact_settings_json(raw);
            if let Ok(bytes) = serde_json::to_vec_pretty(&redacted) {
                entries.push(("settings_redacted.json".to_string(), bytes));
            }
        }
    }

    entries.extend(recent_logs);
    let included_files = entries.len();
    let size_bytes = write_store_zip(output_zip, &entries)?;

    Ok(OutputSummary {
        ok: true,
        output_zip: output_zip.to_string_lossy().into_owned(),
        size_bytes,
        included_files,
    })
}

fn main() {
    let args = Args::parse();
    let data_dir = args.data_dir.unwrap_or_else(beaver_core::app_data_dir);
    let output_zip = args.output.unwrap_or_else(|| {
        data_dir
            .join("crashes")
            .join(format!("beaver_diag_{}.zip", Local::now().format("%Y%m%d_%H%M%S")))
    });

    match build_diagnostic_zip(&data_dir, &output_zip) {
        Ok(summary) => {
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string(&summary).unwrap_or_else(|_| "{}".into())
                );
            } else {
                println!(
                    "Beaver 诊断包已生成: {} ({} bytes, {} 个文件)",
                    summary.output_zip, summary.size_bytes, summary.included_files
                );
            }
        }
        Err(e) => {
            eprintln!("生成诊断包失败: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn crc32_matches_standard_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn redacts_sensitive_settings_and_writes_valid_zip() {
        let raw = json!({
            "webdav_url": "https://secret.example.com/dav",
            "webdav_username": "alice@secret.com",
            "custom_danmu_api_url": "https://my-danmu.local",
            "osd_auto_hide_sec": 3
        });
        let redacted = redact_settings_json(raw);
        let serialized = redacted.to_string();
        assert!(!serialized.contains("secret.example.com"));
        assert!(!serialized.contains("alice@secret.com"));
        assert!(!serialized.contains("my-danmu.local"));
        assert_eq!(redacted["webdav_url"], "[REDACTED]");
        assert_eq!(redacted["osd_auto_hide_sec"], 3);

        let tmp = std::env::temp_dir().join(format!(
            "beaver_crash_test_{}",
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(tmp.join("crashes")).unwrap();
        fs::write(tmp.join("crashes").join("panic_test.log"), "sample panic").unwrap();

        let out_zip = tmp.join("diag.zip");
        let summary = build_diagnostic_zip(&tmp, &out_zip).unwrap();
        assert!(summary.ok);
        assert!(summary.included_files >= 2);

        let bytes = fs::read(&out_zip).unwrap();
        assert_eq!(&bytes[0..4], b"PK\x03\x04");
        assert!(bytes.windows(4).any(|w| w == b"PK\x05\x06"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
