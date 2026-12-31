use std::time::Instant;

use beaver_danmaku::{
    DanmakuComment, DanmakuFilterConfig, DanmakuFilterSet, DanmakuMode, compute_heatmap,
};

const HEATMAP_BUCKETS: usize = 96;
const FIXED_LIFETIME_SEC: f32 = 4.0;

/// 单条屏幕渲染中的弹幕实例
#[derive(Debug, Clone)]
pub struct DanmakuItem {
    pub _id: u64,
    pub text: String,
    pub mode: DanmakuMode,
    /// 滚动模式为横向归一化进度 `[0.0, 1.4]`；顶/底固定模式为 `[0.0, 1.0]` 寿命比例
    pub progress: f32,
    pub lane: usize,
    /// 每秒推进比例（滚动约 0.11/s；固定为 1/4.0s = 0.25/s）
    pub speed_norm: f32,
    /// RGB 颜色（不带 alpha）
    pub color_rgb: u32,
}

/// 支持真实时间轴投递、屏蔽过滤与密度热力图的高刷弹幕引擎
pub struct DanmakuEngine {
    pub items: Vec<DanmakuItem>,
    pub enabled: bool,
    pub opacity_pct: u8,
    pub area_fraction: f32,
    pub offset_sec: f64,
    pub source_name: String,
    pub filter_config: DanmakuFilterConfig,
    /// 原始与过滤后的时间轴弹幕池
    raw_pool: Vec<DanmakuComment>,
    filtered_pool: Vec<DanmakuComment>,
    /// 96 槽位高斯平滑密度热力图 (`[0.0, 1.0]`)
    pub heatmap: Vec<f32>,
    next_cursor: usize,
    last_media_pos: f64,
    pool_duration_sec: f64,
    /// 顶/底/滚动三类无碰撞轨道的占用时间戳（秒）
    scroll_lane_busy: Vec<f64>,
    top_lane_busy: Vec<f64>,
    bottom_lane_busy: Vec<f64>,
    next_id: u64,
    last_tick: Instant,
    fps_window_start: Instant,
    fps_frames: u32,
    pub current_fps: f32,
}

impl DanmakuEngine {
    pub fn new() -> Self {
        let now = Instant::now();
        let lane_count = 14;
        Self {
            items: Vec::new(),
            enabled: true,
            opacity_pct: 90,
            area_fraction: 0.5,
            offset_sec: 0.0,
            source_name: String::new(),
            filter_config: DanmakuFilterConfig::default(),
            raw_pool: Vec::new(),
            filtered_pool: Vec::new(),
            heatmap: vec![0.0; HEATMAP_BUCKETS],
            next_cursor: 0,
            last_media_pos: -1.0,
            pool_duration_sec: 1440.0,
            scroll_lane_busy: vec![0.0; lane_count],
            top_lane_busy: vec![0.0; lane_count],
            bottom_lane_busy: vec![0.0; lane_count],
            next_id: 1,
            last_tick: now,
            fps_window_start: now,
            fps_frames: 0,
            current_fps: 0.0,
        }
    }

    pub fn set_area_label(&mut self, label: &str) {
        self.area_fraction = match label.trim() {
            "1/4 屏" => 0.25,
            "全屏" => 1.0,
            _ => 0.5,
        };
    }

    pub fn area_label(&self) -> &'static str {
        if self.area_fraction <= 0.3 {
            "1/4 屏"
        } else if self.area_fraction >= 0.9 {
            "全屏"
        } else {
            "半屏"
        }
    }

    pub fn pool_count(&self) -> usize {
        self.filtered_pool.len()
    }

    /// 注入真实时间轴弹幕池并重新计算屏蔽过滤与密度热力图
    pub fn load_pool(
        &mut self,
        source_name: impl Into<String>,
        comments: Vec<DanmakuComment>,
        duration_sec: f64,
    ) {
        self.source_name = source_name.into();
        self.raw_pool = comments;
        self.pool_duration_sec = duration_sec.max(120.0);
        self.rebuild_filtered_and_heatmap();
        // 切入真实时间轴池后清理旧渲染项并重置游标
        self.items.clear();
        self.next_cursor = 0;
        self.last_media_pos = -1.0;
        self.scroll_lane_busy.fill(0.0);
        self.top_lane_busy.fill(0.0);
        self.bottom_lane_busy.fill(0.0);
    }

    /// 更新过滤配置并即时刷新过滤后的弹幕池与热力图
    pub fn set_filter_config(&mut self, cfg: DanmakuFilterConfig) {
        self.filter_config = cfg;
        if !self.raw_pool.is_empty() {
            self.rebuild_filtered_and_heatmap();
            self.items.clear();
            self.next_cursor = 0;
            self.last_media_pos = -1.0;
        }
    }

    fn rebuild_filtered_and_heatmap(&mut self) {
        let filter = DanmakuFilterSet::compile(&self.filter_config);
        self.filtered_pool = filter.filter_comments(&self.raw_pool);
        self.heatmap = compute_heatmap(
            &self.filtered_pool,
            self.pool_duration_sec,
            HEATMAP_BUCKETS,
        );
    }

    pub fn update_duration(&mut self, duration_sec: f64) {
        if duration_sec > 30.0 && (duration_sec - self.pool_duration_sec).abs() > 5.0 {
            self.pool_duration_sec = duration_sec;
            if !self.filtered_pool.is_empty() {
                self.heatmap = compute_heatmap(
                    &self.filtered_pool,
                    self.pool_duration_sec,
                    HEATMAP_BUCKETS,
                );
            }
        }
    }

    fn alloc_lane(busy: &mut [f64], now_sec: f64, duration_sec: f64) -> usize {
        let mut best_idx = 0;
        let mut earliest = f64::MAX;
        for (idx, slot) in busy.iter().enumerate() {
            if *slot <= now_sec {
                busy[idx] = now_sec + duration_sec;
                return idx;
            }
            if *slot < earliest {
                earliest = *slot;
                best_idx = idx;
            }
        }
        busy[best_idx] = now_sec + duration_sec;
        best_idx
    }

    fn spawn_timeline_comment(&mut self, c: &DanmakuComment, media_pos: f64) {
        let id = self.next_id;
        self.next_id += 1;
        let (speed_norm, lane) = match c.mode {
            DanmakuMode::Scroll => {
                let spd = 0.105 + ((id % 3) as f32) * 0.012;
                let l = Self::alloc_lane(&mut self.scroll_lane_busy, media_pos, 2.2);
                (spd, l)
            }
            DanmakuMode::Top => {
                let l = Self::alloc_lane(
                    &mut self.top_lane_busy,
                    media_pos,
                    FIXED_LIFETIME_SEC as f64,
                );
                (1.0 / FIXED_LIFETIME_SEC, l)
            }
            DanmakuMode::Bottom => {
                let l = Self::alloc_lane(
                    &mut self.bottom_lane_busy,
                    media_pos,
                    FIXED_LIFETIME_SEC as f64,
                );
                (1.0 / FIXED_LIFETIME_SEC, l)
            }
        };
        self.items.push(DanmakuItem {
            _id: id,
            text: c.text.clone(),
            mode: c.mode,
            progress: 0.0,
            lane,
            speed_norm,
            color_rgb: c.color_rgb,
        });
    }

    /// 推进一帧弹幕坐标、时间轴投递与 FPS 滑动统计
    pub fn tick(&mut self, paused: bool, speed: f64, media_pos_sec: f64) {
        let now = Instant::now();
        let dt = now
            .duration_since(self.last_tick)
            .as_secs_f32()
            .clamp(0.0, 0.1);
        self.last_tick = now;

        self.fps_frames += 1;
        let elapsed_fps = now.duration_since(self.fps_window_start).as_secs_f32();
        if elapsed_fps >= 0.5 {
            self.current_fps = (self.fps_frames as f32) / elapsed_fps;
            self.fps_frames = 0;
            self.fps_window_start = now;
        }

        if paused || !self.enabled {
            return;
        }

        // 真实时间轴同步（支持 Seek 跳变检测）
        if !self.filtered_pool.is_empty() {
            let eff_pos = (media_pos_sec + self.offset_sec).max(0.0);
            if self.last_media_pos < 0.0 || (eff_pos - self.last_media_pos).abs() > 2.0 {
                self.items.clear();
                self.scroll_lane_busy.fill(0.0);
                self.top_lane_busy.fill(0.0);
                self.bottom_lane_busy.fill(0.0);
                let window_start = (eff_pos - 1.5).max(0.0);
                self.next_cursor = self
                    .filtered_pool
                    .partition_point(|c| c.time_sec < window_start);
            }
            self.last_media_pos = eff_pos;

            let mut spawned = 0usize;
            let pool_len = self.filtered_pool.len();
            while self.next_cursor < pool_len && spawned < 16 {
                let t = self.filtered_pool[self.next_cursor].time_sec;
                if t > eff_pos {
                    break;
                }
                let comment = self.filtered_pool[self.next_cursor].clone();
                self.next_cursor += 1;
                self.spawn_timeline_comment(&comment, eff_pos);
                spawned += 1;
            }
        }

        let mult = (speed as f32).clamp(0.25, 4.0);
        for item in &mut self.items {
            item.progress += item.speed_norm * mult * dt;
        }
        self.items.retain(|item| match item.mode {
            DanmakuMode::Scroll => item.progress <= 1.38,
            DanmakuMode::Top | DanmakuMode::Bottom => item.progress <= 1.0,
        });
    }

    pub fn active_count(&self) -> u32 {
        if !self.enabled {
            0
        } else {
            self.items.len() as u32
        }
    }
}
