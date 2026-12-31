//! Beaver 弹幕引擎：支持 B 站本地 XML、弹弹play / 自定义 `danmu_api`、屏蔽过滤与密度热力图。

pub mod filter;
pub mod heatmap;
pub mod model;
pub mod parser;
pub mod source;

pub use filter::DanmakuFilterSet;
pub use heatmap::compute_heatmap;
pub use model::{DanmakuComment, DanmakuFilterConfig, DanmakuMode, DanmakuPool};
pub use parser::{DanmakuError, parse_bilibili_xml, parse_dandanplay_json};
pub use source::{
    DandanAuth, DanmakuClient, DanmakuQuery, clean_danmaku_keyword, normalize_danmu_base_url,
};
