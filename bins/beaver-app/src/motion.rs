use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui_kit::{ScrollHandle, point, px};

// ─────────────────────────────────────────────────────────────────────────────
// 缓动曲线（精确三次贝塞尔牛顿迭代 + 二分兜底）
// ─────────────────────────────────────────────────────────────────────────────

fn sample_bezier_axis(p1: f32, p2: f32, u: f32) -> f32 {
    let inv = 1.0 - u;
    3.0 * inv * inv * u * p1 + 3.0 * inv * u * u * p2 + u * u * u
}

fn sample_bezier_deriv(p1: f32, p2: f32, u: f32) -> f32 {
    let inv = 1.0 - u;
    3.0 * inv * inv * p1 + 6.0 * inv * u * (p2 - p1) + 3.0 * u * u * (1.0 - p2)
}

/// 标准三次贝塞尔缓动函数 `cubic-bezier(p1x, p1y, p2x, p2y)`
pub fn cubic_bezier(p1x: f32, p1y: f32, p2x: f32, p2y: f32, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }

    // 8 次牛顿迭代求解 x(u) = t
    let mut u = t;
    for _ in 0..8 {
        let x = sample_bezier_axis(p1x, p2x, u) - t;
        if x.abs() < 1e-5 {
            return sample_bezier_axis(p1y, p2y, u).clamp(0.0, 1.0);
        }
        let d = sample_bezier_deriv(p1x, p2x, u);
        if d.abs() < 1e-6 {
            break;
        }
        u = (u - x / d).clamp(0.0, 1.0);
    }

    // 牛顿未收敛时使用二分法兜底保证单调精确
    let mut lo = 0.0f32;
    let mut hi = 1.0f32;
    u = t;
    for _ in 0..16 {
        let x = sample_bezier_axis(p1x, p2x, u);
        if (x - t).abs() < 1e-5 {
            break;
        }
        if x < t {
            lo = u;
        } else {
            hi = u;
        }
        u = (lo + hi) * 0.5;
    }
    sample_bezier_axis(p1y, p2y, u).clamp(0.0, 1.0)
}

/// Flutter / HillsLite 经典 FastOutSlowIn 加减速曲线
#[inline]
pub fn ease_fast_out_slow_in(t: f32) -> f32 {
    cubic_bezier(0.4, 0.0, 0.2, 1.0, t)
}

/// 拖拽释放续接专用：干脆起步 + 长尾柔和减速
#[inline]
pub fn ease_emphasized_decelerate(t: f32) -> f32 {
    cubic_bezier(0.05, 0.7, 0.1, 1.0, t)
}

/// 标准三次缓出曲线
#[allow(dead_code)]
#[inline]
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    1.0 - inv * inv * inv
}

/// 标准三次缓入缓出曲线
#[allow(dead_code)]
#[inline]
pub fn ease_in_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        let inv = -2.0 * t + 2.0;
        1.0 - (inv * inv * inv) * 0.5
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 精确解析临界阻尼二阶弹簧平滑滚动管理器
// ─────────────────────────────────────────────────────────────────────────────

/// 滚动轴方向
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollAxis {
    Vertical,
    Horizontal,
}

/// 精确解析求解临界阻尼二阶弹簧（零过冲，连续滚动自动叠加动量）
pub fn step_critically_damped_spring(
    pos: f32,
    vel: f32,
    target: f32,
    omega: f32,
    dt: f32,
) -> (f32, f32) {
    let x0 = pos - target;
    let e = (-omega * dt).exp();
    let c2 = vel + omega * x0;
    let new_pos = target + (x0 + c2 * dt) * e;
    let new_vel = (vel - omega * c2 * dt) * e;
    (new_pos, new_vel)
}

#[derive(Clone)]
struct SmoothAxisState {
    handle: ScrollHandle,
    axis: ScrollAxis,
    pos: f32,
    target: f32,
    vel: f32,
    omega: f32,
    last_written: f32,
    active: bool,
}

/// 管理整页与各横排卡片轨道的临界阻尼平滑滚动
pub struct SmoothScrollManager {
    axes: HashMap<String, SmoothAxisState>,
    last_tick: Instant,
}

impl Default for SmoothScrollManager {
    fn default() -> Self {
        Self::new()
    }
}

impl SmoothScrollManager {
    pub fn new() -> Self {
        Self {
            axes: HashMap::new(),
            last_tick: Instant::now(),
        }
    }

    fn read_axis(handle: &ScrollHandle, axis: ScrollAxis) -> (f32, f32) {
        let off = handle.offset();
        let max = handle.max_offset();
        match axis {
            ScrollAxis::Vertical => (f32::from(off.y), f32::from(max.y).max(0.0)),
            ScrollAxis::Horizontal => (f32::from(off.x), f32::from(max.x).max(0.0)),
        }
    }

    fn write_axis(handle: &ScrollHandle, axis: ScrollAxis, val: f32) {
        let cur = handle.offset();
        match axis {
            ScrollAxis::Vertical => handle.set_offset(point(cur.x, px(val))),
            ScrollAxis::Horizontal => handle.set_offset(point(px(val), cur.y)),
        }
    }

    /// 累加一次滚动目标位移（正值向上/向左回滚，负值向下/向右推进）
    pub fn add_delta(
        &mut self,
        key: &str,
        handle: &ScrollHandle,
        axis: ScrollAxis,
        delta_px: f32,
        omega: f32,
    ) {
        let any_active = self.axes.values().any(|s| s.active);
        if !any_active {
            self.last_tick = Instant::now();
        }

        let (actual, max_scroll) = Self::read_axis(handle, axis);
        let state = self
            .axes
            .entry(key.to_string())
            .or_insert_with(|| SmoothAxisState {
                handle: handle.clone(),
                axis,
                pos: actual,
                target: actual,
                vel: 0.0,
                omega,
                last_written: actual,
                active: false,
            });
        state.handle = handle.clone();
        state.axis = axis;
        state.omega = omega;

        // 若此前静止，或用户通过拖拽滚动条/触控板外部改写了位置，立即对齐当前真实位置
        if !state.active || (actual - state.last_written).abs() > 2.0 {
            state.pos = actual;
            state.target = actual;
            state.vel = 0.0;
            state.last_written = actual;
        }

        state.target = (state.target + delta_px).clamp(-max_scroll, 0.0);
        if (state.target - state.pos).abs() >= 0.25 {
            state.active = true;
        }
    }

    /// 立即停止指定滚动轴（用于高精度触控板接管或页面切换复位）
    pub fn cancel(&mut self, key: &str) {
        if let Some(state) = self.axes.get_mut(key) {
            let (actual, _) = Self::read_axis(&state.handle, state.axis);
            state.pos = actual;
            state.target = actual;
            state.vel = 0.0;
            state.last_written = actual;
            state.active = false;
        }
    }

    /// 推进所有活动弹簧；返回是否仍有动画需要下一帧继续驱动
    pub fn tick(&mut self, now: Instant) -> bool {
        let dt = now
            .saturating_duration_since(self.last_tick)
            .as_secs_f32()
            .clamp(0.001, 0.033);
        self.last_tick = now;

        let mut still_active = false;
        for state in self.axes.values_mut() {
            if !state.active {
                continue;
            }
            let (actual, max_scroll) = Self::read_axis(&state.handle, state.axis);
            // 检测到滚动条拖拽或触控板外部插手，自动让位避免抢控制权
            if (actual - state.last_written).abs() > 2.5 {
                state.pos = actual;
                state.target = actual;
                state.vel = 0.0;
                state.last_written = actual;
                state.active = false;
                continue;
            }

            state.target = state.target.clamp(-max_scroll, 0.0);
            let (mut new_pos, mut new_vel) =
                step_critically_damped_spring(state.pos, state.vel, state.target, state.omega, dt);

            if new_pos < -max_scroll {
                new_pos = -max_scroll;
                new_vel = 0.0;
            } else if new_pos > 0.0 {
                new_pos = 0.0;
                new_vel = 0.0;
            }

            if (new_pos - state.target).abs() < 0.25 && new_vel.abs() < 2.0 {
                let snapped = state.target.round().clamp(-max_scroll, 0.0);
                state.pos = state.target;
                state.vel = 0.0;
                state.last_written = snapped;
                state.active = false;
                Self::write_axis(&state.handle, state.axis, snapped);
            } else {
                let snapped = new_pos.round().clamp(-max_scroll, 0.0);
                state.pos = new_pos;
                state.vel = new_vel;
                state.active = true;
                still_active = true;
                if (snapped - state.last_written).abs() >= 0.5 {
                    state.last_written = snapped;
                    Self::write_axis(&state.handle, state.axis, snapped);
                }
            }
        }
        still_active
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// HillsLite Hero 滑动与切换动画状态机
// ─────────────────────────────────────────────────────────────────────────────

const HERO_CLICK_SLOP_PX: f32 = 8.0;
const HERO_DRAG_SPAN_RATIO: f32 = 0.65;
const HERO_SWITCH_DURATION_MS: f32 = 620.0;
const HERO_RELEASE_DURATION_MAX_MS: f32 = 440.0;
const HERO_RELEASE_DURATION_MIN_MS: f32 = 180.0;
const HERO_SNAPBACK_DURATION_MS: f32 = 280.0;

#[derive(Debug, Clone)]
struct HeroDragState {
    start_x: f32,
    current_x: f32,
    max_abs_dx: f32,
    last_x: f32,
    last_time: Instant,
    velocity_x: f32,
}

#[derive(Debug, Clone)]
struct HeroTransition {
    from_idx: usize,
    to_idx: usize,
    /// +1 表示切下一张（内容向左推进），-1 表示切上一张（内容向右推进）
    direction: i8,
    from_drag: bool,
    start_progress: f32,
    started_at: Instant,
    duration: Duration,
}

#[derive(Debug, Clone)]
struct HeroSnapBack {
    start_dx: f32,
    started_at: Instant,
    duration: Duration,
}

/// 拖拽释放后的结果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeroDragOutcome {
    /// 移动未超过阈值，判定为点击 Hero 进详情页
    Clicked,
    /// 已切换到新索引（并已无缝启动续接动画）
    Switched(usize),
    /// 未达到切换阈值，平滑回弹至当前封面
    SnappedBack,
}

/// 次要图层（切换时的旧图，或拖拽/回弹时的相邻预览图）
#[derive(Debug, Clone, Copy)]
pub struct HeroSecondarySlide {
    pub index: usize,
    pub bg_x: f32,
    pub bg_opacity: f32,
    pub meta_x: f32,
    pub meta_opacity: f32,
    /// true 表示绘制在主层之上（拖拽预览新图），false 表示绘制在主层之下（切换时的旧图）
    pub above_primary: bool,
}

/// 当前帧 Hero 渲染所需的几何与透明度快照
#[derive(Debug, Clone, Copy)]
pub struct HeroVisualFrame {
    pub primary_index: usize,
    pub primary_bg_x: f32,
    pub primary_bg_opacity: f32,
    pub primary_meta_x: f32,
    pub primary_meta_opacity: f32,
    pub secondary: Option<HeroSecondarySlide>,
    /// `(from_idx, to_idx, progress)` 用于底部指示条平滑宽度/透明度过渡
    pub dot_transition: Option<(usize, usize, f32)>,
}

/// 复刻 HillsLite 的 Hero 背景墙交互与动画状态机
pub struct HeroMotion {
    drag: Option<HeroDragState>,
    transition: Option<HeroTransition>,
    snap_back: Option<HeroSnapBack>,
    wheel_accum_x: f32,
    last_wheel_switch: Option<Instant>,
    last_wheel_event: Option<Instant>,
}

impl Default for HeroMotion {
    fn default() -> Self {
        Self::new()
    }
}

impl HeroMotion {
    pub fn new() -> Self {
        Self {
            drag: None,
            transition: None,
            snap_back: None,
            wheel_accum_x: 0.0,
            last_wheel_switch: None,
            last_wheel_event: None,
        }
    }

    #[inline]
    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// 启动一次 Hero 切换动画
    pub fn start_transition(
        &mut self,
        from_idx: usize,
        to_idx: usize,
        direction: i8,
        from_drag: bool,
        start_progress: f32,
        now: Instant,
    ) {
        if from_idx == to_idx {
            return;
        }
        let dir = if direction < 0 { -1 } else { 1 };
        let sp = start_progress.clamp(0.0, 0.90);
        let duration_ms = if from_drag {
            ((1.0 - sp) * HERO_RELEASE_DURATION_MAX_MS)
                .clamp(HERO_RELEASE_DURATION_MIN_MS, HERO_RELEASE_DURATION_MAX_MS)
        } else {
            HERO_SWITCH_DURATION_MS
        };
        self.snap_back = None;
        self.transition = Some(HeroTransition {
            from_idx,
            to_idx,
            direction: dir,
            from_drag,
            start_progress: sp,
            started_at: now,
            duration: Duration::from_secs_f32(duration_ms / 1000.0),
        });
    }

    /// 开始鼠标左键拖拽 Hero
    pub fn begin_drag(&mut self, x: f32, now: Instant) {
        self.snap_back = None;
        self.drag = Some(HeroDragState {
            start_x: x,
            current_x: x,
            max_abs_dx: 0.0,
            last_x: x,
            last_time: now,
            velocity_x: 0.0,
        });
    }

    /// 更新拖拽坐标并平滑估算横向速度（px/s）
    pub fn update_drag(&mut self, x: f32, now: Instant) {
        if let Some(d) = &mut self.drag {
            let dt = now.saturating_duration_since(d.last_time).as_secs_f32();
            if dt >= 0.002 {
                let inst_v = (x - d.last_x) / dt;
                d.velocity_x = d.velocity_x * 0.6 + inst_v * 0.4;
                d.last_x = x;
                d.last_time = now;
            }
            d.current_x = x;
            let abs_dx = (x - d.start_x).abs();
            if abs_dx > d.max_abs_dx {
                d.max_abs_dx = abs_dx;
            }
        }
    }

    /// 结束拖拽并判定：点击 / 切换上一张或下一张 / 平滑回弹
    pub fn end_drag(
        &mut self,
        x: f32,
        banner_count: usize,
        active_idx: usize,
        viewport_w: f32,
        now: Instant,
    ) -> HeroDragOutcome {
        let Some(mut d) = self.drag.take() else {
            return HeroDragOutcome::SnappedBack;
        };
        let dt = now.saturating_duration_since(d.last_time).as_secs_f32();
        if dt >= 0.002 {
            let inst_v = (x - d.last_x) / dt;
            d.velocity_x = d.velocity_x * 0.6 + inst_v * 0.4;
        }
        d.current_x = x;
        let dx = d.current_x - d.start_x;
        let max_abs_dx = d.max_abs_dx.max(dx.abs());

        if max_abs_dx <= HERO_CLICK_SLOP_PX {
            return HeroDragOutcome::Clicked;
        }
        if banner_count <= 1 {
            self.snap_back = Some(HeroSnapBack {
                start_dx: dx,
                started_at: now,
                duration: Duration::from_secs_f32(HERO_SNAPBACK_DURATION_MS / 1000.0),
            });
            return HeroDragOutcome::SnappedBack;
        }

        let vw = viewport_w.max(320.0);
        let threshold = (vw * 0.14).clamp(72.0, 140.0);
        let drag_span = vw * HERO_DRAG_SPAN_RATIO;
        let cur_idx = active_idx % banner_count;

        let switch_next = dx <= -threshold || (d.velocity_x <= -360.0 && dx < -18.0);
        let switch_prev = dx >= threshold || (d.velocity_x >= 360.0 && dx > 18.0);

        if switch_next {
            let next_idx = (cur_idx + 1) % banner_count;
            let start_p = (-dx / drag_span).clamp(0.0, 0.90);
            self.start_transition(cur_idx, next_idx, 1, true, start_p, now);
            HeroDragOutcome::Switched(next_idx)
        } else if switch_prev {
            let prev_idx = (cur_idx + banner_count - 1) % banner_count;
            let start_p = (dx / drag_span).clamp(0.0, 0.90);
            self.start_transition(cur_idx, prev_idx, -1, true, start_p, now);
            HeroDragOutcome::Switched(prev_idx)
        } else {
            self.snap_back = Some(HeroSnapBack {
                start_dx: dx,
                started_at: now,
                duration: Duration::from_secs_f32(HERO_SNAPBACK_DURATION_MS / 1000.0),
            });
            HeroDragOutcome::SnappedBack
        }
    }

    /// 处理 Hero 上的横向滚轮/触控板横滑（220ms 空闲清零，420ms 冷却防连跳）
    /// 返回 `Some(1)` 表示切下一张，`Some(-1)` 表示切上一张。
    pub fn push_wheel_x(&mut self, delta_x_px: f32, now: Instant) -> Option<i8> {
        if let Some(last_ev) = self.last_wheel_event
            && now.saturating_duration_since(last_ev) > Duration::from_millis(220)
        {
            self.wheel_accum_x = 0.0;
        }
        self.last_wheel_event = Some(now);

        if let Some(last_sw) = self.last_wheel_switch
            && now.saturating_duration_since(last_sw) < Duration::from_millis(420)
        {
            return None;
        }

        self.wheel_accum_x += delta_x_px;
        if self.wheel_accum_x <= -40.0 {
            self.wheel_accum_x = 0.0;
            self.last_wheel_switch = Some(now);
            Some(1)
        } else if self.wheel_accum_x >= 40.0 {
            self.wheel_accum_x = 0.0;
            self.last_wheel_switch = Some(now);
            Some(-1)
        } else {
            None
        }
    }

    /// 清理已完成动画；返回是否仍有动画帧需要继续调度
    pub fn tick(&mut self, now: Instant) -> bool {
        if let Some(tr) = &self.transition
            && now.saturating_duration_since(tr.started_at) >= tr.duration
        {
            self.transition = None;
        }
        if let Some(sb) = &self.snap_back
            && now.saturating_duration_since(sb.started_at) >= sb.duration
        {
            self.snap_back = None;
        }
        self.transition.is_some() || self.snap_back.is_some()
    }

    /// 采样当前帧的主/次背景层与文案层位置、透明度及指示条插值
    pub fn sample(
        &self,
        active_idx: usize,
        banner_count: usize,
        viewport_w: f32,
        now: Instant,
    ) -> HeroVisualFrame {
        if banner_count == 0 {
            return HeroVisualFrame {
                primary_index: 0,
                primary_bg_x: 0.0,
                primary_bg_opacity: 1.0,
                primary_meta_x: 0.0,
                primary_meta_opacity: 1.0,
                secondary: None,
                dot_transition: None,
            };
        }

        let vw = viewport_w.max(320.0);
        let cur = active_idx % banner_count;

        // 1. 实时拖拽优先级最高
        if let Some(d) = &self.drag {
            let dx = d.current_x - d.start_x;
            return Self::sample_drag_offset(cur, banner_count, vw, dx);
        }

        // 2. 短距拖放回弹
        if let Some(sb) = &self.snap_back {
            let raw_t = (now.saturating_duration_since(sb.started_at).as_secs_f32()
                / sb.duration.as_secs_f32().max(0.001))
            .clamp(0.0, 1.0);
            let eased = ease_emphasized_decelerate(raw_t);
            let dx = sb.start_dx * (1.0 - eased);
            return Self::sample_drag_offset(cur, banner_count, vw, dx);
        }

        // 3. HillsLite 切换动画（双层视差 + 无缝交叉淡入淡出 + 文案错峰位移）
        if let Some(tr) = &self.transition {
            let raw_t = (now.saturating_duration_since(tr.started_at).as_secs_f32()
                / tr.duration.as_secs_f32().max(0.001))
            .clamp(0.0, 1.0);
            let eased = if tr.from_drag {
                ease_emphasized_decelerate(raw_t)
            } else {
                ease_fast_out_slow_in(raw_t)
            };
            let p = (tr.start_progress + (1.0 - tr.start_progress) * eased).clamp(0.0, 1.0);
            let dir = tr.direction as f32;

            return HeroVisualFrame {
                primary_index: tr.to_idx % banner_count,
                primary_bg_x: dir * vw * 0.10 * (1.0 - p),
                primary_bg_opacity: (p * 1.15).clamp(0.0, 1.0),
                primary_meta_x: dir * 56.0 * (1.0 - p),
                primary_meta_opacity: ((p - 0.08) / 0.92).clamp(0.0, 1.0),
                secondary: Some(HeroSecondarySlide {
                    index: tr.from_idx % banner_count,
                    bg_x: -dir * vw * 0.09 * p,
                    bg_opacity: (1.0 - p * 0.85).clamp(0.0, 1.0),
                    meta_x: -dir * 48.0 * p,
                    meta_opacity: (1.0 - p * 1.25).clamp(0.0, 1.0),
                    above_primary: false,
                }),
                dot_transition: Some((tr.from_idx % banner_count, tr.to_idx % banner_count, p)),
            };
        }

        // 4. 静止状态
        HeroVisualFrame {
            primary_index: cur,
            primary_bg_x: 0.0,
            primary_bg_opacity: 1.0,
            primary_meta_x: 0.0,
            primary_meta_opacity: 1.0,
            secondary: None,
            dot_transition: None,
        }
    }

    fn sample_drag_offset(
        active_idx: usize,
        banner_count: usize,
        vw: f32,
        dx: f32,
    ) -> HeroVisualFrame {
        if banner_count <= 1 || dx.abs() < 0.5 {
            return HeroVisualFrame {
                primary_index: active_idx,
                primary_bg_x: (dx * 0.06).clamp(-vw * 0.04, vw * 0.04),
                primary_bg_opacity: 1.0,
                primary_meta_x: dx * 0.25,
                primary_meta_opacity: 1.0,
                secondary: None,
                dot_transition: None,
            };
        }

        let dir = if dx < 0.0 { 1.0 } else { -1.0 };
        let neighbor_idx = if dx < 0.0 {
            (active_idx + 1) % banner_count
        } else {
            (active_idx + banner_count - 1) % banner_count
        };
        let drag_span = vw * HERO_DRAG_SPAN_RATIO;
        let u = (dx.abs() / drag_span).clamp(0.0, 1.0);

        HeroVisualFrame {
            primary_index: active_idx,
            primary_bg_x: (dx * 0.14).clamp(-vw * 0.095, vw * 0.095),
            primary_bg_opacity: (1.0 - u * 0.60).clamp(0.0, 1.0),
            primary_meta_x: dx * 0.45,
            primary_meta_opacity: (1.0 - u * 1.45).clamp(0.0, 1.0),
            secondary: Some(HeroSecondarySlide {
                index: neighbor_idx,
                bg_x: dir * vw * 0.10 * (1.0 - u),
                bg_opacity: (u * 1.15).clamp(0.0, 1.0),
                meta_x: dir * 64.0 * (1.0 - u),
                meta_opacity: ((u - 0.12) / 0.88).clamp(0.0, 1.0),
                above_primary: true,
            }),
            dot_transition: Some((active_idx, neighbor_idx, u)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_curves_hit_endpoints_and_are_monotonic() {
        for f in [
            ease_fast_out_slow_in,
            ease_emphasized_decelerate,
            ease_out_cubic,
            ease_in_out_cubic,
        ] {
            assert!((f(0.0) - 0.0).abs() < 1e-4);
            assert!((f(1.0) - 1.0).abs() < 1e-4);
            let mut prev = -0.001;
            for step in 0..=40 {
                let t = step as f32 / 40.0;
                let v = f(t);
                assert!(v >= prev - 1e-4, "easing non-monotonic at t={t}: {v} < {prev}");
                prev = v;
            }
        }
        // FastOutSlowIn 应呈现缓起步→中段加速→柔和减速
        assert!(ease_fast_out_slow_in(0.2) < 0.2);
        assert!(ease_fast_out_slow_in(0.5) > 0.7);
    }

    #[test]
    fn critically_damped_spring_converges_without_overshoot_and_accumulates_momentum() {
        let mut pos = 0.0;
        let mut vel = 0.0;
        let target = -300.0;
        let omega = 13.0;
        let dt = 1.0 / 60.0;

        for _ in 0..60 {
            let (np, nv) = step_critically_damped_spring(pos, vel, target, omega, dt);
            assert!(np >= target - 1e-3, "spring overshot target: {np} < {target}");
            assert!(np <= pos + 1e-4, "spring moved backwards: {np} > {pos}");
            pos = np;
            vel = nv;
        }
        assert!((pos - target).abs() < 0.5);

        // 运动中叠加目标位移时保留正动量（同向继续加速）
        let (p_mid, v_mid) = step_critically_damped_spring(0.0, 0.0, -200.0, omega, dt * 4.0);
        let (p_next, v_next) = step_critically_damped_spring(p_mid, v_mid, -450.0, omega, dt);
        assert!(v_next < v_mid && p_next < p_mid);
    }

    #[test]
    fn hero_motion_distinguishes_click_switch_and_snapback() {
        let t0 = Instant::now();
        let mut hm = HeroMotion::new();

        // 轻微抖动 (<= 8px) 判定为点击
        hm.begin_drag(500.0, t0);
        hm.update_drag(495.0, t0 + Duration::from_millis(50));
        assert_eq!(
            hm.end_drag(496.0, 6, 1, 1280.0, t0 + Duration::from_millis(120)),
            HeroDragOutcome::Clicked
        );

        // 长距离左滑切换下一张并启动续接动画
        hm.begin_drag(600.0, t0);
        hm.update_drag(400.0, t0 + Duration::from_millis(180));
        assert_eq!(
            hm.end_drag(380.0, 6, 1, 1280.0, t0 + Duration::from_millis(220)),
            HeroDragOutcome::Switched(2)
        );
        let mid = hm.sample(2, 6, 1280.0, t0 + Duration::from_millis(260));
        assert_eq!(mid.primary_index, 2);
        assert!(mid.secondary.is_some());
        assert!(mid.dot_transition.is_some());

        // 短距慢拖回弹
        let t1 = t0 + Duration::from_secs(2);
        hm.tick(t1);
        hm.begin_drag(600.0, t1);
        hm.update_drag(565.0, t1 + Duration::from_millis(300));
        assert_eq!(
            hm.end_drag(565.0, 6, 2, 1280.0, t1 + Duration::from_millis(450)),
            HeroDragOutcome::SnappedBack
        );
        assert!(hm.tick(t1 + Duration::from_millis(480)));
    }

    #[test]
    fn hero_wheel_x_respects_threshold_and_cooldown() {
        let t0 = Instant::now();
        let mut hm = HeroMotion::new();

        // 累计不足 40px 不切换
        assert_eq!(hm.push_wheel_x(-20.0, t0), None);
        // 达到阈值触发下一张
        assert_eq!(hm.push_wheel_x(-25.0, t0 + Duration::from_millis(40)), Some(1));
        // 冷却期内忽略连续滚动
        assert_eq!(hm.push_wheel_x(-100.0, t0 + Duration::from_millis(180)), None);
        // 超过 420ms 冷却后可切上一张
        assert_eq!(hm.push_wheel_x(60.0, t0 + Duration::from_millis(520)), Some(-1));
    }

    #[test]
    fn page_transition_animates_and_settles() {
        let t0 = Instant::now();
        let mut pt = PageTransition::new();
        assert_eq!(pt.sample(t0), (0.0, 0.0, 1.0, false));

        // Forward：右侧滑入 + 淡入
        pt.trigger(PageTransitionKind::Forward, t0);
        let (dx0, dy0, a0, act0) = pt.sample(t0);
        assert!(act0 && dx0 > 20.0 && dy0 > 0.0 && a0 == 0.0);

        let (dxm, _, am, actm) = pt.sample(t0 + Duration::from_millis(120));
        assert!(actm && dxm < dx0 && dxm > 0.0 && am > a0 && am < 1.0);

        assert_eq!(
            pt.sample(t0 + Duration::from_millis(320)),
            (0.0, 0.0, 1.0, false)
        );

        // Backward：左侧回退入场
        pt.trigger(PageTransitionKind::Backward, t0);
        let (b_dx, _, _, b_act) = pt.sample(t0);
        assert!(b_act && b_dx < -20.0);

        // Reveal：垂直上浮揭示
        pt.trigger(PageTransitionKind::Reveal, t0);
        let (r_dx, r_dy, _, r_act) = pt.sample(t0);
        assert!(r_act && r_dx == 0.0 && r_dy > 10.0);
    }

    #[test]
    fn dropdown_motion_animates_and_settles() {
        let t0 = Instant::now();
        let mut dm = DropdownMotion::new();
        assert_eq!(dm.sample("setting:lang", t0), None);

        dm.trigger("setting:lang", t0);
        let (p0, a0) = dm.sample("setting:lang", t0).expect("active at start");
        assert!((0.0..=0.05).contains(&p0));
        assert!((0.0..=0.05).contains(&a0));

        let (pm, am) = dm
            .sample("setting:lang", t0 + Duration::from_millis(80))
            .expect("active mid-flight");
        assert!(pm > p0 && pm < 1.0);
        assert!(am > a0 && am <= 1.0);

        assert!(dm.tick(t0 + Duration::from_millis(80)));
        assert!(!dm.tick(t0 + Duration::from_millis(250)));
        assert_eq!(dm.sample("setting:lang", t0 + Duration::from_millis(250)), None);

        dm.trigger("server:main", t0);
        dm.trigger("server:gear", t0);
        dm.clear_prefix("server:");
        assert_eq!(dm.sample("server:main", t0), None);
        assert_eq!(dm.sample("server:gear", t0), None);
    }

    #[test]
    fn switch_motion_interpolates_and_reverses_smoothly() {
        let t0 = Instant::now();
        let mut sm = SwitchMotion::new();
        assert_eq!(sm.value("sw-a", false, t0), 0.0);
        assert_eq!(sm.value("sw-a", true, t0), 1.0);

        sm.animate("sw-a", false, true, t0);
        let mid = sm.value("sw-a", true, t0 + Duration::from_millis(90));
        assert!(mid > 0.1 && mid < 0.99, "mid={mid}");

        // 途中反向切换应从当前插值平滑起步而非突跳
        let t_rev = t0 + Duration::from_millis(90);
        sm.animate("sw-a", true, false, t_rev);
        let rev_start = sm.value("sw-a", false, t_rev);
        assert!((rev_start - mid).abs() < 1e-4, "rev_start={rev_start} mid={mid}");

        let rev_mid = sm.value("sw-a", false, t_rev + Duration::from_millis(90));
        assert!(rev_mid < rev_start && rev_mid > 0.0);

        assert!(!sm.tick(t_rev + Duration::from_millis(220)));
        assert_eq!(sm.value("sw-a", false, t_rev + Duration::from_millis(220)), 0.0);
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 下拉菜单 / 悬浮面板从上往下展开动画控制器
// ─────────────────────────────────────────────────────────────────────────────

/// 控制下拉选择框、服务器悬浮面板与折叠展开行的从上往下滑出与渐显动效
pub struct DropdownMotion {
    entries: HashMap<String, Instant>,
    duration: Duration,
}

impl Default for DropdownMotion {
    fn default() -> Self {
        Self::new()
    }
}

impl DropdownMotion {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            duration: Duration::from_millis(210),
        }
    }

    pub fn trigger(&mut self, key: impl Into<String>, now: Instant) {
        self.entries.insert(key.into(), now);
    }

    pub fn clear(&mut self, key: &str) {
        self.entries.remove(key);
    }

    pub fn clear_prefix(&mut self, prefix: &str) {
        self.entries.retain(|k, _| !k.starts_with(prefix));
    }

    pub fn tick(&mut self, now: Instant) -> bool {
        let dur = self.duration;
        self.entries
            .retain(|_, started| now.saturating_duration_since(*started) < dur);
        !self.entries.is_empty()
    }

    /// 采样当前帧展开进度 `(reveal_p, opacity)`；已结束时返回 `None`
    pub fn sample(&self, key: &str, now: Instant) -> Option<(f32, f32)> {
        let started = *self.entries.get(key)?;
        let raw_t = (now.saturating_duration_since(started).as_secs_f32()
            / self.duration.as_secs_f32().max(0.001))
        .clamp(0.0, 1.0);
        if raw_t >= 1.0 {
            return None;
        }
        let reveal_p = ease_emphasized_decelerate(raw_t);
        let opacity = ease_out_cubic((raw_t / 0.62).clamp(0.0, 1.0));
        Some((reveal_p, opacity))
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 拨片开关滑动/变色切换动画控制器
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy)]
struct SwitchAnim {
    from: f32,
    to: f32,
    started_at: Instant,
    duration: Duration,
}

/// 管理所有设置项开关拨片的平滑滑动、轻微拉伸与底色渐变过渡
pub struct SwitchMotion {
    entries: HashMap<&'static str, SwitchAnim>,
}

impl Default for SwitchMotion {
    fn default() -> Self {
        Self::new()
    }
}

impl SwitchMotion {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    /// 触发开关状态切换动画（从当前实际插值位置起步，快速连点也能无缝反向）
    pub fn animate(
        &mut self,
        key: &'static str,
        from_checked: bool,
        to_checked: bool,
        now: Instant,
    ) {
        let cur = self.value(key, from_checked, now);
        self.entries.insert(
            key,
            SwitchAnim {
                from: cur,
                to: if to_checked { 1.0 } else { 0.0 },
                started_at: now,
                duration: Duration::from_millis(180),
            },
        );
    }

    pub fn tick(&mut self, now: Instant) -> bool {
        self.entries
            .retain(|_, a| now.saturating_duration_since(a.started_at) < a.duration);
        !self.entries.is_empty()
    }

    /// 返回当前帧拨片位置 `[0.0, 1.0]`（0.0 = 关闭，1.0 = 开启）
    pub fn value(&self, key: &'static str, current_checked: bool, now: Instant) -> f32 {
        let fallback = if current_checked { 1.0 } else { 0.0 };
        let Some(anim) = self.entries.get(key) else {
            return fallback;
        };
        let raw_t = (now.saturating_duration_since(anim.started_at).as_secs_f32()
            / anim.duration.as_secs_f32().max(0.001))
        .clamp(0.0, 1.0);
        if raw_t >= 1.0 {
            return fallback;
        }
        let eased = ease_fast_out_slow_in(raw_t);
        (anim.from + (anim.to - anim.from) * eased).clamp(0.0, 1.0)
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Google TV 式页面切换与内容揭示转场控制器
// ─────────────────────────────────────────────────────────────────────────────

/// Google TV 页面转场类型
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageTransitionKind {
    /// 顶栏平级 Tab 切换：轻盈上浮 + 淡入
    FadeUp,
    /// 进入子页（详情 / 设置 / 搜索）：右侧柔和推进 + 淡入
    Forward,
    /// 返回上一页：左侧回退入场 + 淡入
    Backward,
    /// 页面数据全部加载完毕切入完整内容：柔和上浮揭示 + 淡入
    Reveal,
}

/// Google TV 风格页面进入/揭示转场动画控制器
pub struct PageTransition {
    active: bool,
    kind: PageTransitionKind,
    started_at: Instant,
    duration: Duration,
}

impl Default for PageTransition {
    fn default() -> Self {
        Self::new()
    }
}

impl PageTransition {
    pub fn new() -> Self {
        Self {
            active: false,
            kind: PageTransitionKind::FadeUp,
            started_at: Instant::now(),
            duration: Duration::from_millis(260),
        }
    }

    /// 触发一次新的页面切换或内容揭示动画
    pub fn trigger(&mut self, kind: PageTransitionKind, now: Instant) {
        self.active = true;
        self.kind = kind;
        self.started_at = now;
        self.duration = match kind {
            PageTransitionKind::FadeUp | PageTransitionKind::Reveal => Duration::from_millis(260),
            PageTransitionKind::Forward | PageTransitionKind::Backward => {
                Duration::from_millis(280)
            }
        };
    }

    /// 采样当前帧位移与透明度：返回 `(offset_x, offset_y, opacity, is_active)`
    pub fn sample(&mut self, now: Instant) -> (f32, f32, f32, bool) {
        if !self.active {
            return (0.0, 0.0, 1.0, false);
        }
        let elapsed = now.saturating_duration_since(self.started_at).as_secs_f32();
        let total = self.duration.as_secs_f32().max(0.001);
        let raw_t = (elapsed / total).clamp(0.0, 1.0);
        if raw_t >= 1.0 {
            self.active = false;
            return (0.0, 0.0, 1.0, false);
        }

        let move_p = ease_emphasized_decelerate(raw_t);
        let alpha_p = ease_out_cubic((raw_t / 0.72).clamp(0.0, 1.0));
        let (dx, dy) = match self.kind {
            PageTransitionKind::FadeUp => (0.0, 18.0 * (1.0 - move_p)),
            PageTransitionKind::Forward => (28.0 * (1.0 - move_p), 6.0 * (1.0 - move_p)),
            PageTransitionKind::Backward => (-26.0 * (1.0 - move_p), 0.0),
            PageTransitionKind::Reveal => (0.0, 14.0 * (1.0 - move_p)),
        };
        (dx, dy, alpha_p, true)
    }
}
