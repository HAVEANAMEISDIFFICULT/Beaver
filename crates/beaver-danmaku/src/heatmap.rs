use crate::model::DanmakuComment;

/// 将弹幕时间分布按视频时长分桶，经 `[0.25, 0.5, 0.25]` 3 点平滑后归一化至 `[0.0, 1.0]`
pub fn compute_heatmap(comments: &[DanmakuComment], duration_sec: f64, buckets: usize) -> Vec<f32> {
    if buckets == 0 {
        return Vec::new();
    }
    if comments.is_empty() || !duration_sec.is_finite() || duration_sec <= 0.1 {
        return vec![0.0; buckets];
    }

    let mut raw = vec![0.0_f32; buckets];
    let inv_dur = 1.0 / duration_sec;
    for c in comments {
        if !c.time_sec.is_finite() || c.time_sec < 0.0 {
            continue;
        }
        let ratio = (c.time_sec * inv_dur).clamp(0.0, 0.999999);
        let idx = (ratio * buckets as f64) as usize;
        if idx < buckets {
            raw[idx] += 1.0;
        }
    }

    // 3 点高斯近似平滑
    let mut smoothed = vec![0.0_f32; buckets];
    if buckets == 1 {
        smoothed[0] = raw[0];
    } else {
        for i in 0..buckets {
            let left = if i > 0 { raw[i - 1] } else { raw[i] };
            let center = raw[i];
            let right = if i + 1 < buckets { raw[i + 1] } else { raw[i] };
            smoothed[i] = 0.25 * left + 0.5 * center + 0.25 * right;
        }
    }

    let max_val = smoothed.iter().copied().fold(0.0_f32, f32::max);
    if max_val <= 1e-6 {
        return vec![0.0; buckets];
    }
    for v in &mut smoothed {
        *v = (*v / max_val).clamp(0.0, 1.0);
    }
    smoothed
}
