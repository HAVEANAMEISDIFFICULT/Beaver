use std::path::Path;

use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteTreeW, RegOpenKeyExW, RegSetValueExW,
};
use windows::core::PCWSTR;

const SCHEME_ROOT_KEY: &str = r"Software\Classes\beaver";
const SCHEME_ICON_KEY: &str = r"Software\Classes\beaver\DefaultIcon";
const SCHEME_CMD_KEY: &str = r"Software\Classes\beaver\shell\open\command";

/// `beaver://` 自定义协议解析后的深链目标
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BeaverDeepLink {
    Play {
        server_id: Option<String>,
        item_id: String,
    },
    Detail {
        server_id: Option<String>,
        item_id: String,
    },
    Search {
        query: String,
    },
    Settings,
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hi = (bytes[i + 1] as char).to_digit(16);
                let lo = (bytes[i + 2] as char).to_digit(16);
                if let (Some(h), Some(l)) = (hi, lo) {
                    out.push(((h << 4) | l) as u8);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query_params(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|s| !s.is_empty())
        .filter_map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            let dk = percent_decode(k).to_ascii_lowercase();
            let dv = percent_decode(v);
            if dk.is_empty() { None } else { Some((dk, dv)) }
        })
        .collect()
}

fn find_param(params: &[(String, String)], key: &str) -> Option<String> {
    params
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
        .filter(|v| !v.is_empty())
}

/// 解析 `beaver://` 深链 URL（支持大小写不敏感前缀与 UTF-8 percent-decode）
pub fn parse_beaver_url(raw: &str) -> Option<BeaverDeepLink> {
    let trimmed = raw.trim();
    if trimmed.len() < 9 || !trimmed[..9].eq_ignore_ascii_case("beaver://") {
        return None;
    }
    let rest = &trimmed[9..];
    let (path_part, query_part) = rest.split_once('?').unwrap_or((rest, ""));
    let action = path_part
        .trim_matches('/')
        .split('/')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let params = parse_query_params(query_part);

    match action.as_str() {
        "play" => {
            let item_id = find_param(&params, "item_id")
                .or_else(|| find_param(&params, "id"))?;
            Some(BeaverDeepLink::Play {
                server_id: find_param(&params, "server_id"),
                item_id,
            })
        }
        "detail" => {
            let item_id = find_param(&params, "item_id")
                .or_else(|| find_param(&params, "id"))?;
            Some(BeaverDeepLink::Detail {
                server_id: find_param(&params, "server_id"),
                item_id,
            })
        }
        "search" => {
            let query = find_param(&params, "q")
                .or_else(|| find_param(&params, "query"))
                .unwrap_or_default();
            Some(BeaverDeepLink::Search { query })
        }
        "settings" => Some(BeaverDeepLink::Settings),
        _ => None,
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn set_reg_sz(hkey: HKEY, name: Option<&str>, value: &str) -> Result<(), String> {
    let name_w = name.map(to_wide_null);
    let val_w = to_wide_null(value);
    let bytes = unsafe {
        std::slice::from_raw_parts(val_w.as_ptr() as *const u8, val_w.len() * 2)
    };
    let status = unsafe {
        RegSetValueExW(
            hkey,
            name_w
                .as_ref()
                .map(|w| PCWSTR(w.as_ptr()))
                .unwrap_or(PCWSTR::null()),
            Some(0),
            REG_SZ,
            Some(bytes),
        )
    };
    if status.0 == 0 {
        Ok(())
    } else {
        Err(format!("写入注册表值失败: code={}", status.0))
    }
}

/// 在当前用户注册表 `HKCU\Software\Classes\beaver` 注册 URL Scheme（无需管理员权限）
pub fn register_beaver_url_scheme(exe_path: &Path) -> Result<(), String> {
    let root_w = to_wide_null(SCHEME_ROOT_KEY);
    let mut hroot = HKEY::default();
    let st = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(root_w.as_ptr()),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hroot,
            None,
        )
    };
    if st.0 != 0 {
        return Err(format!("创建协议主键失败: code={}", st.0));
    }
    let r1 = set_reg_sz(hroot, None, "URL:Beaver Media Protocol");
    let r2 = set_reg_sz(hroot, Some("URL Protocol"), "");
    unsafe {
        let _ = RegCloseKey(hroot);
    }
    r1?;
    r2?;

    let icon_w = to_wide_null(SCHEME_ICON_KEY);
    let mut hicon = HKEY::default();
    let st_icon = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(icon_w.as_ptr()),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hicon,
            None,
        )
    };
    if st_icon.0 != 0 {
        return Err(format!("创建协议图标键失败: code={}", st_icon.0));
    }
    let icon_val = format!("\"{}\",0", exe_path.display());
    let r_icon = set_reg_sz(hicon, None, &icon_val);
    unsafe {
        let _ = RegCloseKey(hicon);
    }
    r_icon?;

    let cmd_w = to_wide_null(SCHEME_CMD_KEY);
    let mut hcmd = HKEY::default();
    let st2 = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(cmd_w.as_ptr()),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hcmd,
            None,
        )
    };
    if st2.0 != 0 {
        return Err(format!("创建协议命令键失败: code={}", st2.0));
    }
    let cmd_val = format!("\"{}\" \"%1\"", exe_path.display());
    let r3 = set_reg_sz(hcmd, None, &cmd_val);
    unsafe {
        let _ = RegCloseKey(hcmd);
    }
    r3
}

/// 从 `HKCU\Software\Classes\beaver` 移除 URL Scheme
pub fn unregister_beaver_url_scheme() -> Result<(), String> {
    let root_w = to_wide_null(SCHEME_ROOT_KEY);
    let st = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(root_w.as_ptr())) };
    // ERROR_FILE_NOT_FOUND = 2
    if st.0 == 0 || st.0 == 2 {
        Ok(())
    } else {
        Err(format!("移除协议键失败: code={}", st.0))
    }
}

/// 检查当前用户是否已注册 `beaver://` 协议
pub fn is_beaver_url_scheme_registered() -> bool {
    let cmd_w = to_wide_null(SCHEME_CMD_KEY);
    let mut hcmd = HKEY::default();
    let st = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(cmd_w.as_ptr()),
            Some(0),
            KEY_READ,
            &mut hcmd,
        )
    };
    if st.0 == 0 {
        unsafe {
            let _ = RegCloseKey(hcmd);
        }
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_deep_link_routes_and_utf8_percent_decode() {
        assert_eq!(
            parse_beaver_url("beaver://play?server_id=s1&item_id=m42"),
            Some(BeaverDeepLink::Play {
                server_id: Some("s1".into()),
                item_id: "m42".into()
            })
        );
        assert_eq!(
            parse_beaver_url("BEAVER://detail?item_id=ep9"),
            Some(BeaverDeepLink::Detail {
                server_id: None,
                item_id: "ep9".into()
            })
        );
        assert_eq!(
            parse_beaver_url("beaver://search?q=%E8%8A%99%E8%8E%89%E8%8E%B2"),
            Some(BeaverDeepLink::Search {
                query: "芙莉莲".into()
            })
        );
        assert_eq!(
            parse_beaver_url("beaver://settings"),
            Some(BeaverDeepLink::Settings)
        );
        assert_eq!(parse_beaver_url("https://example.com"), None);
        assert_eq!(parse_beaver_url("beaver://unknown"), None);
        assert_eq!(parse_beaver_url("beaver://play"), None);
    }
}
