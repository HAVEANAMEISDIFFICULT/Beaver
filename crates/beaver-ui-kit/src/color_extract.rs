use image::imageops::FilterType;

/// 从海报/剧照提取的暗色影院动态配色令牌（RGBA8 格式）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccentPalette {
    pub primary_rgba: u32,
    pub glow_rgba: u32,
    /// Google TV Hero 动态环境光（约 21% 柔和不透明度）
    pub ambient_glow_rgba: u32,
    pub surface_tint_rgba: u32,
    pub badge_rgba: u32,
}

impl Default for AccentPalette {
    fn default() -> Self {
        Self::from_rgb(0x38, 0xBD, 0xF8)
    }
}

impl AccentPalette {
    pub fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        // 钳位亮度避免过暗/过灰影响暗色主题按钮对比度
        let (rr, gg, bb) = normalize_for_dark_theme(r, g, b);
        let base = ((rr as u32) << 24) | ((gg as u32) << 16) | ((bb as u32) << 8);
        Self {
            primary_rgba: base | 0xFF,
            glow_rgba: base | 0x44,
            ambient_glow_rgba: base | 0x36,
            surface_tint_rgba: base | 0x1E,
            badge_rgba: base | 0x33,
        }
    }
}

/// 当没有封面图片时，基于标题哈希生成一个稳定且悦目的主题色板
pub fn fallback_palette_for_title(title: &str) -> AccentPalette {
    let presets: &[(u8, u8, u8)] = &[
        (0x38, 0xBD, 0xF8), // 冰川青
        (0x81, 0x8C, 0xF8), // 靛蓝
        (0xF5, 0x9E, 0x0B), // 琥珀金
        (0x34, 0xD3, 0x99), // 翡翠绿
        (0xF4, 0x72, 0xB6), // 霓虹粉
        (0xA7, 0x8B, 0xFA), // 紫罗兰
        (0xFB, 0x71, 0x85), // 珊瑚红
    ];
    let hash = title
        .bytes()
        .fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
    let (r, g, b) = presets[hash % presets.len()];
    AccentPalette::from_rgb(r, g, b)
}

/// 解码图像字节并提取最具视觉表现力的影院主题主色
pub fn extract_palette_from_bytes(bytes: &[u8]) -> Option<AccentPalette> {
    let img = image::load_from_memory(bytes).ok()?;
    let small = img.resize_exact(32, 32, FilterType::Triangle).to_rgba8();

    let mut best_score = -1.0f32;
    let mut best_rgb = (0x38u8, 0xBDu8, 0xF8u8);
    let mut r_sum = 0u64;
    let mut g_sum = 0u64;
    let mut b_sum = 0u64;
    let mut count = 0u64;

    for px in small.pixels() {
        if px[3] < 128 {
            continue;
        }
        let (r, g, b) = (px[0], px[1], px[2]);
        r_sum += r as u64;
        g_sum += g as u64;
        b_sum += b as u64;
        count += 1;

        let (sat, lum) = rgb_sat_lum(r, g, b);
        // 偏向饱和度高且明度适中（非死黑/惨白）的颜色
        let lum_weight = 1.0 - ((lum - 0.5).abs() * 2.0);
        let score = sat * 0.75 + lum_weight * 0.25;
        if score > best_score && sat > 0.12 {
            best_score = score;
            best_rgb = (r, g, b);
        }
    }

    if best_score < 0.0 && count > 0 {
        best_rgb = (
            (r_sum / count) as u8,
            (g_sum / count) as u8,
            (b_sum / count) as u8,
        );
    }

    Some(AccentPalette::from_rgb(best_rgb.0, best_rgb.1, best_rgb.2))
}

fn rgb_sat_lum(r: u8, g: u8, b: u8) -> (f32, f32) {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let lum = (max + min) * 0.5;
    let delta = max - min;
    let sat = if delta < 1e-4 {
        0.0
    } else {
        delta / (1.0 - (2.0 * lum - 1.0).abs()).max(1e-4)
    };
    (sat, lum)
}

fn normalize_for_dark_theme(r: u8, g: u8, b: u8) -> (u8, u8, u8) {
    let max = r.max(g).max(b) as f32;
    if max < 110.0 {
        let scale = if max < 1.0 { 1.0 } else { 155.0 / max };
        let rr = ((r as f32 * scale).min(245.0)) as u8;
        let gg = ((g as f32 * scale).min(245.0)) as u8;
        let bb = ((b as f32 * scale).min(245.0)) as u8;
        return (rr.max(70), gg.max(70), bb.max(70));
    }
    (r, g, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba, RgbaImage};
    use std::io::Cursor;

    fn make_png(r: u8, g: u8, b: u8) -> Vec<u8> {
        let img = RgbaImage::from_pixel(16, 16, Rgba([r, g, b, 255]));
        let mut buf = Cursor::new(Vec::new());
        img.write_to(&mut buf, ImageFormat::Png).unwrap();
        buf.into_inner()
    }

    #[test]
    fn extracts_dominant_hue_and_lifts_dark_colors() {
        let red_png = make_png(220, 40, 60);
        let pal = extract_palette_from_bytes(&red_png).unwrap();
        let r = (pal.primary_rgba >> 24) & 0xFF;
        let g = (pal.primary_rgba >> 16) & 0xFF;
        let b = (pal.primary_rgba >> 8) & 0xFF;
        assert!(r > g && r > b, "red should dominate: rgb=({r},{g},{b})");

        let dark_blue_png = make_png(10, 20, 50);
        let dark_pal = extract_palette_from_bytes(&dark_blue_png).unwrap();
        let dr = (dark_pal.primary_rgba >> 24) & 0xFF;
        let db = (dark_pal.primary_rgba >> 8) & 0xFF;
        assert!(db > dr && db >= 140, "dark blue should be lifted for readability: rgb=({dr},?,{db})");
    }
}
