use serde::{Deserialize, Serialize};

/// 媒体服务器类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    #[default]
    Emby,
    Jellyfin,
    FnOs,
}

impl ProviderKind {
    pub const ALL: &'static [ProviderKind] = &[Self::Emby, Self::Jellyfin, Self::FnOs];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Emby => "Emby",
            Self::Jellyfin => "Jellyfin",
            Self::FnOs => "飞牛影视",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Emby => "emby",
            Self::Jellyfin => "jellyfin",
            Self::FnOs => "fnos",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "jellyfin" => Self::Jellyfin,
            "fnos" | "trim" | "trim.media" | "飞牛" | "飞牛影视" => Self::FnOs,
            _ => Self::Emby,
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Self::Emby => 8096,
            Self::Jellyfin => 8096,
            Self::FnOs => 5666,
        }
    }
}

/// 按服务器粒度的代理模式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    Direct,
    #[default]
    System,
    Custom,
}

impl ProxyMode {
    pub const ALL: &'static [ProxyMode] = &[Self::Direct, Self::System, Self::Custom];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Direct => "直连",
            Self::System => "跟随系统",
            Self::Custom => "自定义代理",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::System => "system",
            Self::Custom => "custom",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "direct" => Self::Direct,
            "custom" => Self::Custom,
            _ => Self::System,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Direct => Self::System,
            Self::System => Self::Custom,
            Self::Custom => Self::Direct,
        }
    }
}

/// 服务器线路配置（支持多线路测速、优先级与热切）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerRoute {
    pub id: String,
    pub server_id: String,
    pub label: String,
    pub base_url: String,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub last_latency_ms: Option<u32>,
    #[serde(default)]
    pub is_active: bool,
}

/// 媒体服务器配置（运行时 `access_token` 仅存在于内存；持久化层使用 DPAPI 加密）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerConfig {
    pub id: String,
    pub name: String,
    pub kind: ProviderKind,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub access_token: String,
    #[serde(default)]
    pub proxy_mode: ProxyMode,
    #[serde(default)]
    pub custom_proxy_url: Option<String>,
    #[serde(default)]
    pub sort_order: i32,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub routes: Vec<ServerRoute>,
}

fn default_true() -> bool {
    true
}

impl ServerConfig {
    /// 获取当前优先活动线路
    pub fn active_route(&self) -> Option<&ServerRoute> {
        self.routes
            .iter()
            .find(|r| r.is_active)
            .or_else(|| self.routes.iter().min_by_key(|r| r.priority))
    }

    /// 归一化 base_url（去除末尾斜杠）
    pub fn normalize_base_url(raw: &str) -> String {
        raw.trim().trim_end_matches('/').to_string()
    }

    /// 将「服务器地址 + 选填端口 + 选填路径」合并为规范化 `base_url`
    /// - 端口/路径留空时保留地址中自带的端口与路径（兼容整段粘贴）
    /// - 地址省略协议时，端口为 443 自动补 `https://`，其余补 `http://`
    pub fn compose_base_url(address: &str, port: &str, path: &str) -> Result<String, String> {
        let addr_raw = address.trim();
        if addr_raw.is_empty() {
            return Err("请填写服务器地址".to_string());
        }

        let port_raw = port.trim().trim_start_matches(':').trim();
        let parsed_port: Option<u16> = if port_raw.is_empty() {
            None
        } else {
            match port_raw.parse::<u16>() {
                Ok(p) if p > 0 => Some(p),
                _ => return Err("端口号无效，请填写 1~65535 之间的数字".to_string()),
            }
        };

        let lower = addr_raw.to_ascii_lowercase();
        let with_scheme = if lower.starts_with("http://") || lower.starts_with("https://") {
            addr_raw.to_string()
        } else if parsed_port == Some(443) {
            format!("https://{addr_raw}")
        } else {
            format!("http://{addr_raw}")
        };

        let mut parsed = url::Url::parse(&with_scheme)
            .map_err(|_| "服务器地址格式无效，请检查域名或 IP".to_string())?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
            return Err("服务器地址仅支持 http:// 或 https://".to_string());
        }

        if let Some(p) = parsed_port {
            parsed
                .set_port(Some(p))
                .map_err(|_| "端口号无效，请检查地址格式".to_string())?;
        }

        let path_raw = path.trim();
        if !path_raw.is_empty() {
            let trimmed_path = path_raw.trim_matches('/');
            if trimmed_path.is_empty() {
                parsed.set_path("");
            } else {
                parsed.set_path(&format!("/{trimmed_path}"));
            }
        }

        parsed.set_query(None);
        parsed.set_fragment(None);
        Ok(Self::normalize_base_url(parsed.as_str()))
    }

    /// 将完整 `base_url` 拆分为 `(协议+主机, 端口, 路径)` 供编辑弹窗回显
    pub fn split_base_url(base_url: &str) -> (String, String, String) {
        let trimmed = Self::normalize_base_url(base_url);
        let Ok(parsed) = url::Url::parse(&trimmed) else {
            return (trimmed, String::new(), String::new());
        };
        let Some(host) = parsed.host_str() else {
            return (trimmed, String::new(), String::new());
        };
        let host_url = format!("{}://{host}", parsed.scheme());
        let port = parsed.port().map(|p| p.to_string()).unwrap_or_default();
        let raw_path = parsed.path().trim_end_matches('/');
        let path = if raw_path.is_empty() || raw_path == "/" {
            String::new()
        } else {
            raw_path.to_string()
        };
        (host_url, port, path)
    }
}

/// 认证登录凭证
#[derive(Debug, Clone)]
pub enum ServerCredentials {
    Password { username: String, password: String },
    ApiKey { api_key: String, user_id: Option<String> },
}

/// 认证成功后的会话信息
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthSession {
    pub user_id: String,
    pub username: String,
    pub access_token: String,
    pub server_name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::ServerConfig;

    #[test]
    fn compose_and_split_base_url_cases() {
        // 普通 HTTPS 地址
        assert_eq!(
            ServerConfig::compose_base_url("https://emby.hills.com", "", "").unwrap(),
            "https://emby.hills.com"
        );
        // 独立端口 + 路径拼合
        assert_eq!(
            ServerConfig::compose_base_url("https://emby.hills.com", "8920", "emby/").unwrap(),
            "https://emby.hills.com:8920/emby"
        );
        // 整段粘贴且端口/路径留空时保留原端口与路径
        assert_eq!(
            ServerConfig::compose_base_url("https://emby.hills.com:8920/emby/", "", "").unwrap(),
            "https://emby.hills.com:8920/emby"
        );
        // 无协议时自动补全（443 -> https，其他 -> http）
        assert_eq!(
            ServerConfig::compose_base_url("192.168.1.5", "8096", "").unwrap(),
            "http://192.168.1.5:8096"
        );
        assert_eq!(
            ServerConfig::compose_base_url("emby.hills.com", "443", "emby").unwrap(),
            "https://emby.hills.com/emby"
        );
        // 单独填端口/路径覆盖原地址中的对应段
        assert_eq!(
            ServerConfig::compose_base_url("https://emby.hills.com:8096/old", "8920", "/new")
                .unwrap(),
            "https://emby.hills.com:8920/new"
        );
        // IPv6 主机
        assert_eq!(
            ServerConfig::compose_base_url("http://[::1]", "8096", "/jf").unwrap(),
            "http://[::1]:8096/jf"
        );
        // 非法端口校验
        assert!(ServerConfig::compose_base_url("https://a.com", "0", "").is_err());
        assert!(ServerConfig::compose_base_url("https://a.com", "70000", "").is_err());
        assert!(ServerConfig::compose_base_url("https://a.com", "abc", "").is_err());
        assert!(ServerConfig::compose_base_url("   ", "", "").is_err());

        // 编辑回显拆分
        assert_eq!(
            ServerConfig::split_base_url("https://emby.hills.com:8920/emby"),
            (
                "https://emby.hills.com".to_string(),
                "8920".to_string(),
                "/emby".to_string(),
            )
        );
        assert_eq!(
            ServerConfig::split_base_url("https://emby.hills.com/"),
            ("https://emby.hills.com".to_string(), String::new(), String::new())
        );
        assert_eq!(
            ServerConfig::split_base_url("http://[::1]:8096/jf"),
            ("http://[::1]".to_string(), "8096".to_string(), "/jf".to_string())
        );
    }
}
