use serde::{Deserialize, Serialize};

/// 弹幕显示模式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DanmakuMode {
    #[default]
    Scroll,
    Top,
    Bottom,
}

/// 单条标准化时间轴弹幕
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DanmakuComment {
    /// 相对于视频起点的出现时间（秒）
    pub time_sec: f64,
    #[serde(default)]
    pub mode: DanmakuMode,
    /// RGB 颜色（不带 alpha，例如 `0xFFFFFF`）
    #[serde(default = "default_white_rgb")]
    pub color_rgb: u32,
    pub text: String,
    #[serde(default)]
    pub source: String,
}

fn default_white_rgb() -> u32 {
    0xFF_FF_FF
}

/// 弹幕屏蔽过滤配置
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DanmakuFilterConfig {
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub regex_patterns: Vec<String>,
    #[serde(default)]
    pub block_top: bool,
    #[serde(default)]
    pub block_bottom: bool,
    #[serde(default)]
    pub block_color: bool,
}

/// 一次拉取得到的完整弹幕池
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DanmakuPool {
    pub source_name: String,
    pub comments: Vec<DanmakuComment>,
}
