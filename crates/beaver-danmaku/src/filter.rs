use regex::Regex;

use crate::model::{DanmakuComment, DanmakuFilterConfig, DanmakuMode};

/// 预编译后的高性能弹幕过滤器
#[derive(Debug, Default)]
pub struct DanmakuFilterSet {
    keywords_lower: Vec<String>,
    regexes: Vec<Regex>,
    block_top: bool,
    block_bottom: bool,
    block_color: bool,
}

impl DanmakuFilterSet {
    /// 编译过滤规则；非法正则会被安全忽略而不会中断播放
    pub fn compile(cfg: &DanmakuFilterConfig) -> Self {
        let keywords_lower = cfg
            .keywords
            .iter()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let regexes = cfg
            .regex_patterns
            .iter()
            .filter_map(|pat| {
                let trimmed = pat.trim();
                if trimmed.is_empty() {
                    return None;
                }
                Regex::new(trimmed).ok()
            })
            .collect();
        Self {
            keywords_lower,
            regexes,
            block_top: cfg.block_top,
            block_bottom: cfg.block_bottom,
            block_color: cfg.block_color,
        }
    }

    pub fn is_blocked(&self, comment: &DanmakuComment) -> bool {
        if self.block_top && comment.mode == DanmakuMode::Top {
            return true;
        }
        if self.block_bottom && comment.mode == DanmakuMode::Bottom {
            return true;
        }
        if self.block_color && (comment.color_rgb & 0xFF_FF_FF) != 0xFF_FF_FF {
            return true;
        }
        if !self.keywords_lower.is_empty() {
            let lower = comment.text.to_lowercase();
            if self.keywords_lower.iter().any(|kw| lower.contains(kw)) {
                return true;
            }
        }
        if self.regexes.iter().any(|re| re.is_match(&comment.text)) {
            return true;
        }
        false
    }

    pub fn filter_comments(&self, comments: &[DanmakuComment]) -> Vec<DanmakuComment> {
        comments
            .iter()
            .filter(|c| !self.is_blocked(c))
            .cloned()
            .collect()
    }
}
