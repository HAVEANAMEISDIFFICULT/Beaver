use std::io::Cursor;

use image::imageops::{FilterType, blur, crop_imm, resize};
use image::{ImageFormat, Rgba, RgbaImage};

/// 全站统一 Google TV 极深暖炭黑背景底色 `#0E0F12`
pub const CANVAS_BG_RGB: (u8, u8, u8) = (0x0E, 0x0F, 0x12);
pub const CANVAS_BG_RGBA: u32 = 0x0E0F_12FF;

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 生成「顶部锐利原画 → 向下渐进高斯模糊 → 无缝融入深石墨底色」的 Hero 封面图
pub fn build_hero_progressive_blur(bytes: &[u8], bg_rgb: (u8, u8, u8)) -> Option<Vec<u8>> {
    let decoded = image::load_from_memory(bytes).ok()?;
    let (src_w, src_h) = (decoded.width(), decoded.height());
    if src_w < 8 || src_h < 8 {
        return None;
    }

    let sharp = if src_w > 1280 {
        let new_h = ((src_h as u64 * 1280) / src_w as u64).max(16) as u32;
        decoded.resize_exact(1280, new_h, FilterType::Triangle).to_rgba8()
    } else {
        decoded.to_rgba8()
    };

    let (w, h) = sharp.dimensions();
    // 1/4 降采样 + 高斯模糊 + 双线性放大，得到顺滑大半径散景且耗时 < 25ms
    let qw = (w / 4).max(8);
    let qh = (h / 4).max(8);
    let quarter = resize(&sharp, qw, qh, FilterType::Triangle);
    let quarter_blurred = blur(&quarter, 4.5);
    let blurred = resize(&quarter_blurred, w, h, FilterType::Triangle);

    let mut out = RgbaImage::new(w, h);
    let hf = (h.saturating_sub(1)).max(1) as f32;
    let wf = (w.saturating_sub(1)).max(1) as f32;

    for y in 0..h {
        let ty = y as f32 / hf;
        // 0%~38% 保持 100% 锐利高清，38%~84% 渐进切换至柔和散景
        let blur_alpha = smoothstep(0.38, 0.84, ty);
        // 50%~99% 无缝融入页面深石墨底色
        let fade_alpha = smoothstep(0.50, 0.99, ty).powf(1.3);
        // 顶部极轻压暗保证悬浮毛玻璃胶囊顶栏清晰
        let top_scrim = (1.0 - smoothstep(0.0, 0.22, ty)) * 0.24;

        for x in 0..w {
            let tx = x as f32 / wf;
            let sp = sharp.get_pixel(x, y);
            let bp = blurred.get_pixel(x, y);

            // 左侧保护压暗，托底 Logo / 评分 / 简介
            let left_scrim = (1.0 - smoothstep(0.0, 0.56, tx)) * 0.42;
            let scrim = (top_scrim + left_scrim).min(0.55);

            let mut r = sp[0] as f32 * (1.0 - blur_alpha) + bp[0] as f32 * blur_alpha;
            let mut g = sp[1] as f32 * (1.0 - blur_alpha) + bp[1] as f32 * blur_alpha;
            let mut b = sp[2] as f32 * (1.0 - blur_alpha) + bp[2] as f32 * blur_alpha;

            r = r * (1.0 - scrim) + bg_rgb.0 as f32 * scrim;
            g = g * (1.0 - scrim) + bg_rgb.1 as f32 * scrim;
            b = b * (1.0 - scrim) + bg_rgb.2 as f32 * scrim;

            r = r * (1.0 - fade_alpha) + bg_rgb.0 as f32 * fade_alpha;
            g = g * (1.0 - fade_alpha) + bg_rgb.1 as f32 * fade_alpha;
            b = b * (1.0 - fade_alpha) + bg_rgb.2 as f32 * fade_alpha;

            out.put_pixel(
                x,
                y,
                Rgba([
                    r.round().clamp(0.0, 255.0) as u8,
                    g.round().clamp(0.0, 255.0) as u8,
                    b.round().clamp(0.0, 255.0) as u8,
                    255,
                ]),
            );
        }
    }

    let mut buf = Cursor::new(Vec::new());
    out.write_to(&mut buf, ImageFormat::Png).ok()?;
    Some(buf.into_inner())
}

/// 将原始人像/头像图按目标比例裁剪（竖版自动采用 0.18 靠上偏移保脸部完整）、Lanczos3 高清缩放，
/// 并施加 1px 亚像素抗锯齿 SDF 圆形/圆角矩形 Alpha 遮罩，输出带透明通道的 PNG 字节。
pub fn build_cropped_avatar_png(
    bytes: &[u8],
    target_w: u32,
    target_h: u32,
    corner_radius: f32,
) -> Option<Vec<u8>> {
    let decoded = image::load_from_memory(bytes).ok()?;
    let (src_w, src_h) = (decoded.width(), decoded.height());
    if src_w < 4 || src_h < 4 || target_w < 4 || target_h < 4 {
        return None;
    }

    let rgba = decoded.to_rgba8();
    let src_ratio = src_w as f32 / src_h as f32;
    let dst_ratio = target_w as f32 / target_h as f32;

    let (crop_x, crop_y, crop_w, crop_h) = if src_ratio < dst_ratio {
        // 竖版人像（常见 2:3）：按宽满裁高，垂直偏移 0.18 靠上保留额头与面部
        let ch = ((src_w as f32 / dst_ratio).round() as u32).clamp(1, src_h);
        let cy = (((src_h - ch) as f32) * 0.18).round() as u32;
        (0, cy.min(src_h - ch), src_w, ch)
    } else {
        // 横版或等比图：按高满裁宽并水平居中
        let cw = ((src_h as f32 * dst_ratio).round() as u32).clamp(1, src_w);
        let cx = (src_w - cw) / 2;
        (cx, 0, cw, src_h)
    };

    let cropped = crop_imm(&rgba, crop_x, crop_y, crop_w, crop_h).to_image();
    let mut out = resize(&cropped, target_w, target_h, FilterType::Lanczos3);

    // 对所有像素施加 1px 平滑抗锯齿圆角矩形 / 圆形 SDF Alpha 遮罩
    let r = corner_radius
        .min(target_w as f32 * 0.5)
        .min(target_h as f32 * 0.5)
        .max(0.0);
    let cx = target_w as f32 * 0.5;
    let cy = target_h as f32 * 0.5;
    let hx = cx - r;
    let hy = cy - r;

    for y in 0..target_h {
        let py = y as f32 + 0.5;
        let qy = (py - cy).abs() - hy;
        for x in 0..target_w {
            let px = x as f32 + 0.5;
            let qx = (px - cx).abs() - hx;
            let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
            let coverage = (0.5 - dist).clamp(0.0, 1.0);
            let p = out.get_pixel_mut(x, y);
            p[3] = ((p[3] as f32) * coverage).round().clamp(0.0, 255.0) as u8;
        }
    }

    let mut buf = Cursor::new(Vec::new());
    out.write_to(&mut buf, ImageFormat::Png).ok()?;
    Some(buf.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hero_progressive_blur_preserves_top_and_fades_bottom_to_canvas_bg() {
        // 构造上半白下半红的高对比测试图
        let mut src = RgbaImage::new(200, 160);
        for y in 0..160 {
            for x in 0..200 {
                let px = if x % 20 < 10 {
                    Rgba([240, 240, 240, 255])
                } else {
                    Rgba([40, 180, 250, 255])
                };
                src.put_pixel(x, y, px);
            }
        }
        let mut buf = Cursor::new(Vec::new());
        src.write_to(&mut buf, ImageFormat::Png).unwrap();

        let out_bytes = build_hero_progressive_blur(&buf.into_inner(), CANVAS_BG_RGB)
            .expect("progressive blur failed");
        let out = image::load_from_memory(&out_bytes).unwrap().to_rgba8();

        // 底边像素必须无缝融入 CANVAS_BG_RGB（误差 <= 2）
        let bot = out.get_pixel(100, out.height() - 1);
        assert!((bot[0] as i32 - CANVAS_BG_RGB.0 as i32).abs() <= 2, "bot={bot:?}");
        assert!((bot[1] as i32 - CANVAS_BG_RGB.1 as i32).abs() <= 2, "bot={bot:?}");
        assert!((bot[2] as i32 - CANVAS_BG_RGB.2 as i32).abs() <= 2, "bot={bot:?}");

        // 顶部仍保留明显的横向条纹对比度（未被模糊抹平）
        let p_a = out.get_pixel(125, 20);
        let p_b = out.get_pixel(135, 20);
        let diff = (p_a[0] as i32 - p_b[0] as i32).abs();
        assert!(diff > 100, "top should remain sharp, diff={diff}");
    }

    #[test]
    fn cropped_avatar_png_masks_corners_and_preserves_center() {
        // 构造 200×300 竖版测试图：上半区纯红、下半区纯蓝，验证靠上裁剪偏好
        let mut src = RgbaImage::new(200, 300);
        for y in 0..300 {
            let px = if y < 150 {
                Rgba([230, 30, 30, 255])
            } else {
                Rgba([30, 60, 230, 255])
            };
            for x in 0..200 {
                src.put_pixel(x, y, px);
            }
        }
        let mut buf = Cursor::new(Vec::new());
        src.write_to(&mut buf, ImageFormat::Png).unwrap();
        let raw = buf.into_inner();

        // 圆形头像模式 (160×160, radius=80)
        let circle_bytes = build_cropped_avatar_png(&raw, 160, 160, 80.0)
            .expect("circle avatar crop failed");
        let circle = image::load_from_memory(&circle_bytes).unwrap().to_rgba8();
        assert_eq!(circle.dimensions(), (160, 160));
        for &(x, y) in &[(0, 0), (159, 0), (0, 159), (159, 159)] {
            assert_eq!(circle.get_pixel(x, y)[3], 0, "corner ({x},{y}) should be transparent");
        }
        assert_eq!(circle.get_pixel(80, 80)[3], 255);
        let top_mid = circle.get_pixel(80, 10);
        assert_eq!(top_mid[3], 255);
        assert!(top_mid[0] > 180 && top_mid[2] < 80, "top-biased crop should keep red upper zone: {top_mid:?}");

        // 圆角卡片模式 (176×216, radius=28)
        let card_bytes = build_cropped_avatar_png(&raw, 176, 216, 28.0)
            .expect("card avatar crop failed");
        let card = image::load_from_memory(&card_bytes).unwrap().to_rgba8();
        assert_eq!(card.dimensions(), (176, 216));
        for &(x, y) in &[(0, 0), (175, 0), (0, 215), (175, 215)] {
            assert_eq!(card.get_pixel(x, y)[3], 0, "card corner ({x},{y}) should be transparent");
        }
        assert_eq!(card.get_pixel(88, 108)[3], 255);
    }
}
