use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::Parser;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Parser)]
#[command(name = "beaver-updater", about = "Beaver GitHub Releases 开源自动更新器（SHA-256 校验）")]
struct Args {
    /// GitHub 仓库 owner/repo
    #[arg(long, default_value = "HAVEANAMEISDIFFICULT/Beaver")]
    repo: String,
    /// GitHub API 基地址（支持测试覆写）
    #[arg(long, default_value = "https://api.github.com")]
    api_base: String,
    /// 当前运行版本
    #[arg(long, default_value = env!("CARGO_PKG_VERSION"))]
    current_version: String,
    /// 仅检查版本更新而不下载
    #[arg(long, default_value_t = false)]
    check_only: bool,
    /// 更新包下载目录
    #[arg(long)]
    download_dir: Option<PathBuf>,
    /// 期望的 SHA-256 十六进制摘要（若留空则尝试读取发布附带的 SHA256SUMS.txt）
    #[arg(long)]
    expected_sha256: Option<String>,
    /// 以 JSON 格式输出检查与下载结果
    #[arg(long, default_value_t = false)]
    json: bool,
}

#[derive(Debug, Deserialize)]
struct ReleaseDto {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<ReleaseAssetDto>,
}

#[derive(Debug, Clone, Deserialize)]
struct ReleaseAssetDto {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Serialize)]
struct UpdateResult {
    current_version: String,
    latest_version: String,
    has_update: bool,
    release_url: String,
    asset_name: Option<String>,
    downloaded_path: Option<String>,
    sha256_verified: bool,
}

fn parse_semver(v: &str) -> (u64, u64, u64) {
    let clean = v.trim().trim_start_matches(['v', 'V']);
    let mut parts = clean.split(['-', '+']).next().unwrap_or(clean).split('.');
    let major = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (major, minor, patch)
}

fn compare_semver(a: &str, b: &str) -> Ordering {
    parse_semver(a).cmp(&parse_semver(b))
}

fn pick_windows_asset(assets: &[ReleaseAssetDto]) -> Option<&ReleaseAssetDto> {
    assets
        .iter()
        .find(|a| {
            let n = a.name.to_ascii_lowercase();
            n.ends_with(".zip") && (n.contains("win64") || n.contains("windows"))
        })
        .or_else(|| assets.iter().find(|a| a.name.to_ascii_lowercase().ends_with(".zip")))
}

fn parse_sha256sums(text: &str, asset_name: &str) -> Option<String> {
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else { continue };
        let Some(file) = parts.next() else { continue };
        let clean_file = file.trim_start_matches('*');
        if clean_file.eq_ignore_ascii_case(asset_name) && hash.len() == 64 {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

async fn run_updater(
    api_base: &str,
    repo: &str,
    current_version: &str,
    check_only: bool,
    download_dir: &Path,
    expected_sha256: Option<&str>,
) -> Result<UpdateResult, String> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent(concat!("Beaver-Updater/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;

    let url = format!(
        "{}/repos/{repo}/releases/latest",
        api_base.trim_end_matches('/')
    );
    let resp = http
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("请求 GitHub Releases 失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("GitHub API 返回 HTTP {}", resp.status().as_u16()));
    }
    let release: ReleaseDto = resp
        .json()
        .await
        .map_err(|e| format!("解析 Release JSON 失败: {e}"))?;

    let has_update = compare_semver(&release.tag_name, current_version) == Ordering::Greater;
    let asset = pick_windows_asset(&release.assets).cloned();
    let mut result = UpdateResult {
        current_version: current_version.to_string(),
        latest_version: release.tag_name.clone(),
        has_update,
        release_url: release.html_url,
        asset_name: asset.as_ref().map(|a| a.name.clone()),
        downloaded_path: None,
        sha256_verified: false,
    };

    if check_only || !has_update {
        return Ok(result);
    }

    let Some(asset) = asset else {
        return Err("最新 Release 未包含 Windows 便携压缩包资产".into());
    };

    fs::create_dir_all(download_dir).map_err(|e| e.to_string())?;
    let target = download_dir.join(&asset.name);

    let dl = http
        .get(&asset.browser_download_url)
        .send()
        .await
        .map_err(|e| format!("下载更新包失败: {e}"))?;
    if !dl.status().is_success() {
        return Err(format!("下载资产返回 HTTP {}", dl.status().as_u16()));
    }
    let bytes = dl
        .bytes()
        .await
        .map_err(|e| format!("读取更新包失败: {e}"))?;
    fs::write(&target, &bytes).map_err(|e| e.to_string())?;

    let actual_sha = hex::encode(Sha256::digest(&bytes));
    let mut want_sha = expected_sha256.map(|s| s.trim().to_ascii_lowercase());
    if want_sha.is_none()
        && let Some(sums_asset) = release
            .assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        && let Ok(sr) = http.get(&sums_asset.browser_download_url).send().await
        && sr.status().is_success()
        && let Ok(text) = sr.text().await
    {
        want_sha = parse_sha256sums(&text, &asset.name);
    }

    if let Some(expected) = want_sha {
        if actual_sha != expected {
            let _ = fs::remove_file(&target);
            return Err(format!(
                "SHA-256 校验失败，已删除损坏文件！期望 {expected}，实际 {actual_sha}"
            ));
        }
        result.sha256_verified = true;
    }

    result.downloaded_path = Some(target.to_string_lossy().into_owned());
    Ok(result)
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    let dl_dir = args
        .download_dir
        .unwrap_or_else(|| beaver_core::app_data_dir().join("updates"));

    match run_updater(
        &args.api_base,
        &args.repo,
        &args.current_version,
        args.check_only,
        &dl_dir,
        args.expected_sha256.as_deref(),
    )
    .await
    {
        Ok(res) => {
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string(&res).unwrap_or_else(|_| "{}".into())
                );
            } else if res.has_update {
                println!(
                    "发现新版本: {} -> {} ({})",
                    res.current_version, res.latest_version, res.release_url
                );
            } else {
                println!("当前已是最新版本: {}", res.current_version);
            }
        }
        Err(e) => {
            eprintln!("更新检查/下载失败: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn semver_comparison_handles_v_prefix() {
        assert_eq!(compare_semver("v0.2.0", "0.1.9"), Ordering::Greater);
        assert_eq!(compare_semver("v1.0.0", "1.0.0"), Ordering::Equal);
        assert_eq!(compare_semver("0.1.0", "v0.1.1"), Ordering::Less);
    }

    #[tokio::test]
    async fn mock_release_check_download_and_sha256_verification() {
        let payload = b"BEAVER_FAKE_ZIP_CONTENT".to_vec();
        let good_sha = hex::encode(Sha256::digest(&payload));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let base_c = base.clone();
        let payload_c = payload.clone();
        let good_sha_c = good_sha.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                if first.contains("/releases/latest") {
                    let body = format!(
                        r#"{{"tag_name":"v0.2.0","html_url":"https://example.com/r","assets":[{{"name":"Beaver-v0.2.0-win64-portable.zip","browser_download_url":"{base_c}/dl/app.zip"}},{{"name":"SHA256SUMS.txt","browser_download_url":"{base_c}/dl/SHA256SUMS.txt"}}]}}"#
                    );
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                } else if first.contains("/dl/SHA256SUMS.txt") {
                    let body = format!("{good_sha_c}  Beaver-v0.2.0-win64-portable.zip\n");
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                } else {
                    let resp_head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload_c.len()
                    );
                    let _ = s.write_all(resp_head.as_bytes()).await;
                    let _ = s.write_all(&payload_c).await;
                }
            }
        });

        let tmp = std::env::temp_dir().join(format!(
            "beaver_updater_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));

        // 1. check-only
        let chk = run_updater(&base, "beaver/app", "0.1.0", true, &tmp, None)
            .await
            .unwrap();
        assert!(chk.has_update);
        assert_eq!(chk.latest_version, "v0.2.0");
        assert!(chk.downloaded_path.is_none());

        // 2. download + SHA256SUMS.txt 校验通过
        let ok = run_updater(&base, "beaver/app", "0.1.0", false, &tmp, None)
            .await
            .unwrap();
        assert!(ok.sha256_verified);
        let dl_file = PathBuf::from(ok.downloaded_path.unwrap());
        assert!(dl_file.exists());

        // 3. 错误 SHA-256 -> 拒绝并删除文件
        let bad = run_updater(
            &base,
            "beaver/app",
            "0.1.0",
            false,
            &tmp,
            Some("0000000000000000000000000000000000000000000000000000000000000000"),
        )
        .await;
        assert!(bad.is_err());
        assert!(!dl_file.exists());

        let _ = fs::remove_dir_all(&tmp);
    }
}
