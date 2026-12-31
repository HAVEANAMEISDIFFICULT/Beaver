use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN_NAME: &str = "beaver-player";

fn strip_windows_verbatim_prefix(path: &Path) -> String {
    let s = path.to_string_lossy();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

fn find_rc_exe() -> PathBuf {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return PathBuf::from("rc.exe");
    }

    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = fs::read_dir(kits_bin) {
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|ent| ent.path()))
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        for dir in versions.into_iter().rev() {
            let candidate = dir.join("x64").join("rc.exe");
            if candidate.is_file() {
                return candidate;
            }
        }
    }

    PathBuf::from("rc.exe")
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let raw_ico_path = manifest_dir.join("../../assets/icons/beaver.ico");
    let ico_path = fs::canonicalize(&raw_ico_path).unwrap_or(raw_ico_path);
    println!("cargo:rerun-if-changed={}", ico_path.display());

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let rc_path = out_dir.join("beaver_icon.rc");
    let res_path = out_dir.join("beaver_icon.res");

    // 去除 canonicalize() 附加的 \\?\ 前缀，并转义反斜杠供 rc.exe 解析
    let clean_ico = strip_windows_verbatim_prefix(&ico_path).replace('\\', "\\\\");
    // 必须使用整数资源 ID 1（gpui_platform_windows 内部通过 PCWSTR(1) 加载窗口图标）
    let rc_content = format!("1 ICON \"{clean_ico}\"\n");
    fs::write(&rc_path, rc_content).expect("写入 beaver_icon.rc 失败");

    let rc_exe = find_rc_exe();
    let status = Command::new(&rc_exe)
        .args([
            "/nologo",
            "/fo",
            &strip_windows_verbatim_prefix(&res_path),
            &strip_windows_verbatim_prefix(&rc_path),
        ])
        .status()
        .unwrap_or_else(|e| panic!("无法执行 {:?}: {e}", rc_exe));

    if !status.success() {
        panic!("rc.exe 编译图标资源失败 (exit={status})");
    }

    // 仅链接到对应可执行文件，避免影响 cargo test harness
    println!(
        "cargo:rustc-link-arg-bin={BIN_NAME}={}",
        strip_windows_verbatim_prefix(&res_path)
    );
}
