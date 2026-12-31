use windows::Win32::Foundation::{GlobalFree, HGLOBAL};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_CURRENT_USER_IE_PROXY_CONFIG, WinHttpGetIEProxyConfigForCurrentUser,
};

/// 读取当前 Windows 用户的系统代理地址（规范化为带协议头的 URL，如 `http://127.0.0.1:7897`）
pub fn detect_windows_system_proxy() -> Option<String> {
    let mut cfg = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
    let ok = unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut cfg) };
    if ok.is_err() {
        return None;
    }

    let raw_proxy = if !cfg.lpszProxy.is_null() {
        unsafe { cfg.lpszProxy.to_string().ok() }
    } else {
        None
    };

    // 按 WinHTTP 文档使用 GlobalFree 释放返回的字符串指针
    unsafe {
        if !cfg.lpszAutoConfigUrl.is_null() {
            let _ = GlobalFree(Some(HGLOBAL(cfg.lpszAutoConfigUrl.0.cast())));
        }
        if !cfg.lpszProxy.is_null() {
            let _ = GlobalFree(Some(HGLOBAL(cfg.lpszProxy.0.cast())));
        }
        if !cfg.lpszProxyBypass.is_null() {
            let _ = GlobalFree(Some(HGLOBAL(cfg.lpszProxyBypass.0.cast())));
        }
    }

    raw_proxy.and_then(|s| normalize_winhttp_proxy(&s))
}

/// 将 Windows 注册表/WinHTTP 返回的代理字符串解析为标准 URL
/// 支持：
/// - `127.0.0.1:7897` -> `http://127.0.0.1:7897`
/// - `http=127.0.0.1:8080;https=127.0.0.1:8081` -> `http://127.0.0.1:8080`
/// - `socks=127.0.0.1:1080` -> `socks5://127.0.0.1:1080`
/// - `http://127.0.0.1:7890` -> 原样返回
pub fn normalize_winhttp_proxy(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if trimmed.contains('=') {
        let mut fallback = None;
        for part in trimmed.split(';') {
            let part = part.trim();
            if let Some((scheme, addr)) = part.split_once('=') {
                let scheme = scheme.trim().to_ascii_lowercase();
                let addr = addr.trim();
                if addr.is_empty() {
                    continue;
                }
                if scheme == "https" || scheme == "http" {
                    return Some(ensure_scheme(addr, "http"));
                }
                if scheme == "socks" && fallback.is_none() {
                    fallback = Some(ensure_scheme(addr, "socks5"));
                }
            }
        }
        return fallback;
    }

    Some(ensure_scheme(trimmed, "http"))
}

fn ensure_scheme(addr: &str, default_scheme: &str) -> String {
    if addr.contains("://") {
        addr.to_string()
    } else {
        format!("{default_scheme}://{addr}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_winhttp_proxy_formats() {
        assert_eq!(normalize_winhttp_proxy(""), None);
        assert_eq!(normalize_winhttp_proxy("   "), None);
        assert_eq!(
            normalize_winhttp_proxy("127.0.0.1:7897"),
            Some("http://127.0.0.1:7897".into())
        );
        assert_eq!(
            normalize_winhttp_proxy("http://127.0.0.1:7890"),
            Some("http://127.0.0.1:7890".into())
        );
        assert_eq!(
            normalize_winhttp_proxy("socks5://127.0.0.1:1080"),
            Some("socks5://127.0.0.1:1080".into())
        );
        assert_eq!(
            normalize_winhttp_proxy("http=127.0.0.1:8080;https=127.0.0.1:8081"),
            Some("http://127.0.0.1:8080".into())
        );
        assert_eq!(
            normalize_winhttp_proxy("socks=127.0.0.1:1080"),
            Some("socks5://127.0.0.1:1080".into())
        );
    }
}
