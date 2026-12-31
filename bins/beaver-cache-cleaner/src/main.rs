use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use clap::Parser;
use serde::Serialize;

#[derive(Debug, Parser)]
#[command(name = "beaver-cache-cleaner", about = "Beaver 流式磁盘缓存配额与超龄清理工具")]
struct Args {
    /// 待清理的缓存目录（默认使用 Beaver 便携播放器缓存目录）
    #[arg(long)]
    dir: Option<PathBuf>,
    /// 最大允许占用容量（MB）
    #[arg(long, default_value_t = 1024)]
    max_mb: u64,
    /// 超龄清理阈值（小时）
    #[arg(long, default_value_t = 72)]
    max_age_hours: u64,
    /// 仅统计待清理文件而不执行实际删除
    #[arg(long, default_value_t = false)]
    dry_run: bool,
    /// 以 JSON 格式输出清理报告
    #[arg(long, default_value_t = false)]
    json: bool,
}

#[derive(Debug, Default, Serialize)]
struct CleanupReport {
    dir: String,
    dry_run: bool,
    scanned_files: usize,
    removed_files: usize,
    skipped_locked: usize,
    freed_bytes: u64,
    remaining_bytes: u64,
}

struct FileEntry {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
}

fn collect_files(dir: &Path, out: &mut Vec<FileEntry>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if let Ok(meta) = entry.metadata() {
            if meta.is_dir() {
                collect_files(&path, out);
            } else if meta.is_file() {
                out.push(FileEntry {
                    path,
                    size: meta.len(),
                    modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                });
            }
        }
    }
}

fn remove_empty_dirs(dir: &Path, is_root: bool) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_dir() {
            remove_empty_dirs(&path, false);
        }
    }
    if !is_root {
        let _ = fs::remove_dir(dir);
    }
}

fn clean_cache_dir(dir: &Path, max_bytes: u64, max_age: Duration, dry_run: bool) -> CleanupReport {
    let mut report = CleanupReport {
        dir: dir.to_string_lossy().into_owned(),
        dry_run,
        ..Default::default()
    };
    if !dir.is_dir() {
        return report;
    }

    let mut files = Vec::new();
    collect_files(dir, &mut files);
    report.scanned_files = files.len();

    let now = SystemTime::now();
    let mut kept = Vec::new();
    let mut remaining_bytes: u64 = 0;

    // 1. 优先清理超龄孤儿文件
    for f in files {
        let expired = now
            .duration_since(f.modified)
            .map(|age| age > max_age)
            .unwrap_or(false);
        if expired {
            if dry_run {
                report.removed_files += 1;
                report.freed_bytes += f.size;
            } else if fs::remove_file(&f.path).is_ok() {
                report.removed_files += 1;
                report.freed_bytes += f.size;
            } else {
                report.skipped_locked += 1;
                remaining_bytes += f.size;
                kept.push(f);
            }
        } else {
            remaining_bytes += f.size;
            kept.push(f);
        }
    }

    // 2. 若仍超出配额，按修改时间升序淘汰至 85% 水位线
    if remaining_bytes > max_bytes {
        let target_bytes = max_bytes.saturating_mul(85) / 100;
        kept.sort_by_key(|f| f.modified);
        for f in kept {
            if remaining_bytes <= target_bytes {
                break;
            }
            if dry_run {
                report.removed_files += 1;
                report.freed_bytes += f.size;
                remaining_bytes = remaining_bytes.saturating_sub(f.size);
            } else if fs::remove_file(&f.path).is_ok() {
                report.removed_files += 1;
                report.freed_bytes += f.size;
                remaining_bytes = remaining_bytes.saturating_sub(f.size);
            } else {
                report.skipped_locked += 1;
            }
        }
    }

    if !dry_run {
        remove_empty_dirs(dir, true);
    }
    report.remaining_bytes = remaining_bytes;
    report
}

fn main() {
    let args = Args::parse();
    let dir = args.dir.unwrap_or_else(beaver_core::player_cache_dir);
    let max_bytes = args.max_mb.saturating_mul(1024 * 1024);
    let max_age = Duration::from_secs(args.max_age_hours.saturating_mul(3600));
    let report = clean_cache_dir(&dir, max_bytes, max_age, args.dry_run);

    if args.json {
        println!(
            "{}",
            serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_string())
        );
    } else {
        println!(
            "Beaver Cache Cleaner: dir={} dry_run={} scanned={} removed={} locked={} freed={}B remaining={}B",
            report.dir,
            report.dry_run,
            report.scanned_files,
            report.removed_files,
            report.skipped_locked,
            report.freed_bytes,
            report.remaining_bytes
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn dry_run_and_lru_eviction_work() {
        let base = std::env::temp_dir().join(format!(
            "beaver_cleaner_test_{}",
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let sub = base.join("nested");
        fs::create_dir_all(&sub).unwrap();

        let f1 = sub.join("old.bin");
        fs::write(&f1, vec![1u8; 600]).unwrap();
        thread::sleep(Duration::from_millis(25));
        let f2 = base.join("new.bin");
        fs::write(&f2, vec![2u8; 600]).unwrap();

        // dry-run 不删文件
        let dry = clean_cache_dir(&base, 800, Duration::from_secs(3600), true);
        assert_eq!(dry.scanned_files, 2);
        assert_eq!(dry.removed_files, 1);
        assert!(f1.exists() && f2.exists());

        // 实际执行：应淘汰更旧的 f1，保留 f2 并删除空目录 nested
        let real = clean_cache_dir(&base, 800, Duration::from_secs(3600), false);
        assert_eq!(real.removed_files, 1);
        assert!(!f1.exists());
        assert!(f2.exists());
        assert!(!sub.exists());

        let _ = fs::remove_dir_all(&base);
    }
}
