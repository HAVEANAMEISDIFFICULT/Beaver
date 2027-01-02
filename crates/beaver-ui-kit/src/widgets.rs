use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use beaver_core::{MediaItem, ProviderKind};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::hero_blur::{CANVAS_BG_RGBA, build_cropped_avatar_png};

// ─────────────────────────────────────────────────────────────────────────────
// Google TV (Material You Dark) 全局视觉令牌
// ─────────────────────────────────────────────────────────────────────────────

/// Google TV 卡片一级表面色 `#17191E`
pub const GTV_SURFACE_RGBA: u32 = 0x1719_1EFF;
/// Google TV 卡片二级/悬浮表面色 `#1E2128`
pub const GTV_SURFACE_ALT_RGBA: u32 = 0x1E21_28FF;
/// Google TV 标志性亮白药丸 / 焦点高亮白框 `#F1F3F4`
pub const GTV_PILL_WHITE_RGBA: u32 = 0xF1F3_F4FF;
/// 亮白药丸上的深炭黑文字 `#0E0F12`
pub const GTV_INK_DARK_RGBA: u32 = 0x0E0F_12FF;
/// 主文字色 `#F1F3F4`
pub const GTV_TEXT_PRIMARY_RGBA: u32 = 0xF1F3_F4FF;
/// 次要文字色 `#9AA0A6`
pub const GTV_TEXT_SECONDARY_RGBA: u32 = 0x9AA0_A6FF;

/// 返回内置 2:3 竖版海报默认占位图（进程内单实例共享纹理）
pub fn default_poster_placeholder() -> Arc<Image> {
    static IMG: OnceLock<Arc<Image>> = OnceLock::new();
    Arc::clone(IMG.get_or_init(|| {
        let bytes = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/icons/poster-placeholder.jpg"
        ));
        Arc::new(Image::from_bytes(ImageFormat::Jpeg, bytes.to_vec()))
    }))
}

/// 返回内置 16:9 横版封面默认占位图（进程内单实例共享纹理）
pub fn default_backdrop_placeholder() -> Arc<Image> {
    static IMG: OnceLock<Arc<Image>> = OnceLock::new();
    Arc::clone(IMG.get_or_init(|| {
        let bytes = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/icons/backdrop-placeholder.jpg"
        ));
        Arc::new(Image::from_bytes(ImageFormat::Jpeg, bytes.to_vec()))
    }))
}

/// 返回内置演职人员默认占位头像（与真实头像一致施加抗锯齿 SDF 透明遮罩，支持圆形与圆角卡片）
pub fn default_avatar_placeholder(is_circle: bool) -> Arc<Image> {
    static CIRCLE: OnceLock<Arc<Image>> = OnceLock::new();
    static CARD: OnceLock<Arc<Image>> = OnceLock::new();

    let raw = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/icons/avatar-placeholder.jpg"
    ));

    if is_circle {
        Arc::clone(CIRCLE.get_or_init(|| {
            if let Some(png) = build_cropped_avatar_png(raw, 160, 160, 80.0) {
                Arc::new(Image::from_bytes(ImageFormat::Png, png))
            } else {
                Arc::new(Image::from_bytes(ImageFormat::Jpeg, raw.to_vec()))
            }
        }))
    } else {
        Arc::clone(CARD.get_or_init(|| {
            if let Some(png) = build_cropped_avatar_png(raw, 176, 216, 28.0) {
                Arc::new(Image::from_bytes(ImageFormat::Png, png))
            } else {
                Arc::new(Image::from_bytes(ImageFormat::Jpeg, raw.to_vec()))
            }
        }))
    }
}

/// 返回媒体服务器官方透明 Logo（聚合视图回退至 Beaver 图标，进程内单实例共享）
pub fn provider_logo_image(kind: Option<ProviderKind>) -> Arc<Image> {
    static EMBY: OnceLock<Arc<Image>> = OnceLock::new();
    static JELLYFIN: OnceLock<Arc<Image>> = OnceLock::new();
    static FNOS: OnceLock<Arc<Image>> = OnceLock::new();
    static BEAVER: OnceLock<Arc<Image>> = OnceLock::new();

    match kind {
        Some(ProviderKind::Emby) => Arc::clone(EMBY.get_or_init(|| {
            let bytes = include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/icons/provider-emby.png"
            ));
            Arc::new(Image::from_bytes(ImageFormat::Png, bytes.to_vec()))
        })),
        Some(ProviderKind::Jellyfin) => Arc::clone(JELLYFIN.get_or_init(|| {
            let bytes = include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/icons/provider-jellyfin.png"
            ));
            Arc::new(Image::from_bytes(ImageFormat::Png, bytes.to_vec()))
        })),
        Some(ProviderKind::FnOs) => Arc::clone(FNOS.get_or_init(|| {
            let bytes = include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/icons/provider-fnos.png"
            ));
            Arc::new(Image::from_bytes(ImageFormat::Png, bytes.to_vec()))
        })),
        None => Arc::clone(BEAVER.get_or_init(|| {
            let bytes = include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/icons/beaver-icon.png"
            ));
            Arc::new(Image::from_bytes(ImageFormat::Png, bytes.to_vec()))
        })),
    }
}

/// 海报/封面/头像加载中的斜向高光流光扫描层（仅在异步请求 in-flight 时挂载）
pub fn shimmer_light_overlay(phase: f32) -> impl IntoElement {
    let p = phase.rem_euclid(1.0);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            // 前 76% 周期扫过光条，后 24% 留白呼吸避免视觉疲劳
            if p >= 0.76 {
                return;
            }
            let raw = (p / 0.76).clamp(0.0, 1.0);
            let t = raw * raw * (3.0 - 2.0 * raw);

            let x0 = f32::from(bounds.origin.x);
            let y0 = f32::from(bounds.origin.y);
            let w = f32::from(bounds.size.width).max(1.0);
            let h = f32::from(bounds.size.height).max(1.0);
            let slant = (h * 0.36).clamp(24.0, 110.0);
            let beam_w = (w * 0.72).clamp(72.0, 180.0);

            let travel_start = x0 - slant - beam_w;
            let travel_end = x0 + w + slant;
            let beam_left = travel_start + (travel_end - travel_start) * t;

            const STRIPS: usize = 5;
            let strip_w = beam_w / STRIPS as f32;
            for i in 0..STRIPS {
                let u = (i as f32 + 0.5) / STRIPS as f32;
                let bell = (0.5 * (1.0 - (u * std::f32::consts::TAU).cos())).powf(1.35);
                let alpha = (bell * 0.28 * 255.0).round() as u32;
                if alpha < 2 {
                    continue;
                }
                let sx0 = beam_left + i as f32 * strip_w;
                let sx1 = sx0 + strip_w + 0.5;
                let mut pb = PathBuilder::fill();
                pb.move_to(point(px(sx0 + slant), px(y0)));
                pb.line_to(point(px(sx1 + slant), px(y0)));
                pb.line_to(point(px(sx1), px(y0 + h)));
                pb.line_to(point(px(sx0), px(y0 + h)));
                pb.close();
                if let Ok(path) = pb.build() {
                    window.paint_path(path, rgba(0xF1F5_FF00 | alpha));
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

/// 2:3 Google TV 大圆角竖海报卡片（悬停显示 2px 亮白 Focus Ring + 轻微上浮）
pub fn poster_card(
    id: impl Into<ElementId>,
    item: &MediaItem,
    cached_poster: Option<PathBuf>,
    shimmer_phase: Option<f32>,
    width: f32,
) -> Stateful<Div> {
    let height = width * 1.5;
    let progress = item.progress_ratio();

    let cover = if let Some(path) = cached_poster {
        div()
            .absolute()
            .inset(px(-1.))
            .child(
                img(path)
                    .size_full()
                    .rounded(px(13.))
                    .object_fit(ObjectFit::Cover),
            )
            .into_any_element()
    } else {
        let mut ph = div().absolute().inset(px(-1.)).child(
            img(default_poster_placeholder())
                .size_full()
                .rounded(px(13.))
                .object_fit(ObjectFit::Cover),
        );
        if let Some(phase) = shimmer_phase {
            ph = ph.child(shimmer_light_overlay(phase));
        }
        ph.into_any_element()
    };

    let mut frame = div()
        .relative()
        .w(px(width))
        .h(px(height))
        .rounded(px(14.))
        .overflow_hidden()
        .bg(rgba(GTV_SURFACE_RGBA))
        .border_2()
        .border_color(rgba(0xFFFF_FF12))
        .hover(|s| s.border_color(rgba(GTV_PILL_WHITE_RGBA)))
        .child(cover);

    // 未看完时在底部绘制内缩圆角细进度条
    if progress > 0.01 && !item.played {
        frame = frame.child(
            div()
                .absolute()
                .left(px(8.))
                .right(px(8.))
                .bottom(px(6.))
                .h(px(3.))
                .rounded_full()
                .overflow_hidden()
                .bg(rgba(0x0000_0099))
                .child(
                    div()
                        .h_full()
                        .w(relative(progress))
                        .rounded_full()
                        .bg(rgba(GTV_PILL_WHITE_RGBA)),
                ),
        );
    }

    let meta_text = match (item.year, item.community_rating) {
        (Some(y), Some(r)) => format!("{y} · ★ {r:.1}"),
        (Some(y), None) => y.to_string(),
        (None, Some(r)) => format!("★ {r:.1}"),
        (None, None) => item.kind.display_name().to_string(),
    };

    div()
        .id(id)
        .w(px(width + 4.0))
        .pt(px(6.))
        .px(px(2.))
        .flex()
        .flex_col()
        .gap_2()
        .flex_shrink_0()
        .cursor_pointer()
        .hover(|s| s.pt(px(1.)))
        .child(frame)
        .child(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .px(px(2.))
                .child(
                    div()
                        .w_full()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(item.title.clone()),
                )
                .child(
                    div()
                        .w_full()
                        .text_xs()
                        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(meta_text),
                ),
        )
}

/// 16:9 Google TV「继续观看」大横版卡片（280×158px，2px 亮白 Focus Ring + 内缩圆角进度条）
pub fn resume_backdrop_card(
    id: impl Into<ElementId>,
    item: &MediaItem,
    cached_img: Option<PathBuf>,
    shimmer_phase: Option<f32>,
) -> Stateful<Div> {
    let progress = item.progress_ratio().max(0.05);

    let bg_layer = if let Some(path) = cached_img {
        div()
            .absolute()
            .inset(px(-1.))
            .child(
                img(path)
                    .size_full()
                    .rounded(px(15.))
                    .object_fit(ObjectFit::Cover),
            )
            .into_any_element()
    } else {
        let mut ph = div().absolute().inset(px(-1.)).child(
            img(default_backdrop_placeholder())
                .size_full()
                .rounded(px(15.))
                .object_fit(ObjectFit::Cover),
        );
        if let Some(phase) = shimmer_phase {
            ph = ph.child(shimmer_light_overlay(phase));
        }
        ph.into_any_element()
    };

    let display_title = item
        .series_name
        .clone()
        .unwrap_or_else(|| item.title.clone());
    let subtitle = if let Some(code) = item.episode_code() {
        item.overview
            .lines()
            .next()
            .filter(|l| l.starts_with('S'))
            .map(str::to_string)
            .unwrap_or_else(|| format!("{code} · {}", item.title))
    } else if let Some(y) = item.year {
        format!("{y} · 继续观看")
    } else {
        "继续观看".to_string()
    };

    div()
        .id(id)
        .w(px(284.))
        .pt(px(6.))
        .px(px(2.))
        .flex()
        .flex_col()
        .gap_2()
        .flex_shrink_0()
        .cursor_pointer()
        .hover(|s| s.pt(px(1.)))
        .child(
            div()
                .relative()
                .w(px(280.))
                .h(px(158.))
                .rounded(px(16.))
                .overflow_hidden()
                .bg(rgba(GTV_SURFACE_RGBA))
                .border_2()
                .border_color(rgba(0xFFFF_FF14))
                .hover(|s| s.border_color(rgba(GTV_PILL_WHITE_RGBA)))
                .child(bg_layer)
                .child(
                    div()
                        .absolute()
                        .left(px(-2.))
                        .right(px(-2.))
                        .bottom(px(-2.))
                        .h(px(50.))
                        .rounded_b(px(16.))
                        .bg(linear_gradient(
                            180.0,
                            linear_color_stop(rgba(0x0E0F_1200), 0.0),
                            linear_color_stop(rgba(0x0E0F_12BB), 1.0),
                        )),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(10.))
                        .right(px(10.))
                        .bottom(px(8.))
                        .h(px(3.))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(rgba(0xFFFF_FF38))
                        .child(
                            div()
                                .h_full()
                                .w(relative(progress))
                                .rounded_full()
                                .bg(rgba(GTV_PILL_WHITE_RGBA)),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .px(px(2.))
                .child(
                    div()
                        .w_full()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(display_title),
                )
                .child(
                    div()
                        .w_full()
                        .text_xs()
                        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(subtitle),
                ),
        )
}

/// 16:9 Hills 风格「收藏的集」单集横向卡片（280×158px，剧名 + `SxEy - 集标题`）
pub fn favorite_episode_card(
    id: impl Into<ElementId>,
    item: &MediaItem,
    cached_img: Option<PathBuf>,
    shimmer_phase: Option<f32>,
) -> Stateful<Div> {
    let progress = item.progress_ratio();

    let bg_layer = if let Some(path) = cached_img {
        div()
            .absolute()
            .inset(px(-1.))
            .child(
                img(path)
                    .size_full()
                    .rounded(px(15.))
                    .object_fit(ObjectFit::Cover),
            )
            .into_any_element()
    } else {
        let mut ph = div().absolute().inset(px(-1.)).child(
            img(default_backdrop_placeholder())
                .size_full()
                .rounded(px(15.))
                .object_fit(ObjectFit::Cover),
        );
        if let Some(phase) = shimmer_phase {
            ph = ph.child(shimmer_light_overlay(phase));
        }
        ph.into_any_element()
    };

    let display_title = item
        .series_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&item.title)
        .to_string();
    let subtitle = match (item.season_number, item.episode_number) {
        (Some(s), Some(e)) => format!("S{s}E{e} - {}", item.title),
        (None, Some(e)) => format!("E{e} - {}", item.title),
        _ => item.title.clone(),
    };

    let mut frame = div()
        .relative()
        .w(px(280.))
        .h(px(158.))
        .rounded(px(16.))
        .overflow_hidden()
        .bg(rgba(GTV_SURFACE_RGBA))
        .border_2()
        .border_color(rgba(0xFFFF_FF14))
        .hover(|s| s.border_color(rgba(GTV_PILL_WHITE_RGBA)))
        .child(bg_layer);

    if progress > 0.02 && !item.played {
        frame = frame
            .child(
                div()
                    .absolute()
                    .left(px(-2.))
                    .right(px(-2.))
                    .bottom(px(-2.))
                    .h(px(46.))
                    .rounded_b(px(16.))
                    .bg(linear_gradient(
                        180.0,
                        linear_color_stop(rgba(0x0E0F_1200), 0.0),
                        linear_color_stop(rgba(0x0E0F_12BB), 1.0),
                    )),
            )
            .child(
                div()
                    .absolute()
                    .left(px(10.))
                    .right(px(10.))
                    .bottom(px(8.))
                    .h(px(3.))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(rgba(0xFFFF_FF38))
                    .child(
                        div()
                            .h_full()
                            .w(relative(progress))
                            .rounded_full()
                            .bg(rgba(GTV_PILL_WHITE_RGBA)),
                    ),
            );
    }

    div()
        .id(id)
        .w(px(284.))
        .pt(px(6.))
        .px(px(2.))
        .flex()
        .flex_col()
        .gap_2()
        .flex_shrink_0()
        .cursor_pointer()
        .hover(|s| s.pt(px(1.)))
        .child(frame)
        .child(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .px(px(2.))
                .child(
                    div()
                        .w_full()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(display_title),
                )
                .child(
                    div()
                        .w_full()
                        .text_xs()
                        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(subtitle),
                ),
        )
}

/// 16:9 Google TV「为你精选」招牌大横卡（304×171px，图内底部柔和暗角 + 评分/类型徽标）
pub fn featured_backdrop_card(
    id: impl Into<ElementId>,
    item: &MediaItem,
    cached_img: Option<PathBuf>,
    shimmer_phase: Option<f32>,
) -> Stateful<Div> {
    let bg_layer = if let Some(path) = cached_img {
        div()
            .absolute()
            .inset(px(-1.))
            .child(
                img(path)
                    .size_full()
                    .rounded(px(15.))
                    .object_fit(ObjectFit::Cover),
            )
            .into_any_element()
    } else {
        let mut ph = div().absolute().inset(px(-1.)).child(
            img(default_backdrop_placeholder())
                .size_full()
                .rounded(px(15.))
                .object_fit(ObjectFit::Cover),
        );
        if let Some(phase) = shimmer_phase {
            ph = ph.child(shimmer_light_overlay(phase));
        }
        ph.into_any_element()
    };

    let mut badge_parts = Vec::new();
    if let Some(r) = item.community_rating {
        badge_parts.push(format!("★ {r:.1}"));
    }
    if let Some(y) = item.year {
        badge_parts.push(y.to_string());
    }
    if let Some(g) = item.genres.first() {
        badge_parts.push(g.clone());
    }
    let badge_text = badge_parts.join(" · ");

    let desc = if item.overview.is_empty() {
        item.genres.join(" / ")
    } else {
        item.overview.clone()
    };

    div()
        .id(id)
        .w(px(308.))
        .pt(px(6.))
        .px(px(2.))
        .flex()
        .flex_col()
        .gap_2()
        .flex_shrink_0()
        .cursor_pointer()
        .hover(|s| s.pt(px(1.)))
        .child(
            div()
                .relative()
                .w(px(304.))
                .h(px(171.))
                .rounded(px(16.))
                .overflow_hidden()
                .bg(rgba(GTV_SURFACE_RGBA))
                .border_2()
                .border_color(rgba(0xFFFF_FF14))
                .hover(|s| s.border_color(rgba(GTV_PILL_WHITE_RGBA)))
                .child(bg_layer)
                .child(
                    div()
                        .absolute()
                        .left(px(-2.))
                        .right(px(-2.))
                        .bottom(px(-2.))
                        .h(px(68.))
                        .rounded_b(px(16.))
                        .bg(linear_gradient(
                            180.0,
                            linear_color_stop(rgba(0x0E0F_1200), 0.0),
                            linear_color_stop(rgba(0x0E0F_12CC), 1.0),
                        )),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(12.))
                        .right(px(12.))
                        .bottom(px(10.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(0xF1F3_F4EE))
                                .child(badge_text),
                        )
                        .when_some(item.resolution_tag.clone(), |d, tag| {
                            d.child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(6.))
                                    .bg(rgba(0x0E0F_12AA))
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                                    .child(tag),
                            )
                        }),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .px(px(2.))
                .child(
                    div()
                        .w_full()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(item.title.clone()),
                )
                .child(
                    div()
                        .w_full()
                        .text_xs()
                        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(desc),
                ),
        )
}

/// Google TV 纯白高对比主操作药丸按钮（#F1F3F4 底 + #0E0F12 黑字）
pub fn gtv_primary_pill_btn(
    id: impl Into<ElementId>,
    icon: IconName,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(40.))
        .px_5()
        .rounded_full()
        .bg(rgba(GTV_PILL_WHITE_RGBA))
        .text_color(rgba(GTV_INK_DARK_RGBA))
        .flex()
        .items_center()
        .gap_2()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .occlude()
        .hover(|s| s.bg(rgba(0xFFFF_FFFF)))
        .child(icon)
        .child(label.into())
}

/// Google TV 次级毛玻璃操作药丸按钮（半透明白底 + 白字 + 悬停亮白描边）
/// 实心亮红收藏心形图标（沿用 Lucide Heart 路径，尺寸与轮廓图标完全一致）
pub fn filled_red_heart_icon() -> Icon {
    static HEART: OnceLock<Icon> = OnceLock::new();
    HEART
        .get_or_init(|| {
            const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="currentColor" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M2 9.5a5.5 5.5 0 0 1 9.591-3.676.56.56 0 0 0 .818 0A5.49 5.49 0 0 1 22 9.5c0 2.29-1.5 4-3 5.5l-5.492 5.313a2 2 0 0 1-3 .019L5 15c-1.5-1.5-3-3.2-3-5.5" /></svg>"#;
            Icon::default().data(SVG).text_color(rgba(0xF43F_5EFF))
        })
        .clone()
}

pub fn gtv_secondary_pill_btn(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(40.))
        .px_5()
        .rounded_full()
        .bg(rgba(0xFFFF_FF20))
        .border_1()
        .border_color(rgba(0xFFFF_FF26))
        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
        .flex()
        .items_center()
        .gap_2()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .occlude()
        .hover(|s| s.bg(rgba(0xFFFF_FF34)).border_color(rgba(GTV_PILL_WHITE_RGBA)))
        .child(icon.into())
        .child(label.into())
}

/// 顶部悬浮暗炭黑磨砂圆形图标按钮
pub fn floating_circle_btn(id: impl Into<ElementId>, size_px: f32) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(size_px))
        .h(px(size_px))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x1719_1EC8))
        .border_1()
        .border_color(rgba(0xFFFF_FF1E))
        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
        .cursor_pointer()
        .occlude()
        .hover(|s| s.bg(rgba(0x282C_36E0)).border_color(rgba(0xFFFF_FF55)))
}

/// 顶部悬浮暗炭黑磨砂胶囊按钮容器
pub fn floating_pill_btn(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(36.))
        .px_3p5()
        .rounded_full()
        .flex()
        .items_center()
        .gap_2()
        .bg(rgba(0x1719_1EC8))
        .border_1()
        .border_color(rgba(0xFFFF_FF1E))
        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
        .cursor_pointer()
        .occlude()
        .hover(|s| s.bg(rgba(0x282C_36E0)).border_color(rgba(0xFFFF_FF55)))
}

/// Google TV 筛选药丸按钮（选中态纯白黑字）
pub fn chip_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> Stateful<Div> {
    let mut d = div()
        .id(id)
        .px_3p5()
        .py_1p5()
        .rounded_full()
        .text_xs()
        .cursor_pointer()
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .border_1()
        .child(label.into());
    if active {
        d = d
            .bg(rgba(GTV_PILL_WHITE_RGBA))
            .border_color(rgba(GTV_PILL_WHITE_RGBA))
            .text_color(rgba(GTV_INK_DARK_RGBA));
    } else {
        d = d
            .bg(rgba(0xFFFF_FF14))
            .border_color(rgba(0xFFFF_FF18))
            .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
            .hover(|s| s.bg(rgba(0xFFFF_FF24)).border_color(rgba(0xFFFF_FF44)));
    }
    d
}

pub fn section_header(title: impl Into<SharedString>, hint: Option<String>) -> Div {
    let mut row = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_lg()
                .font_weight(FontWeight::BOLD)
                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                .child(title.into()),
        );
    if let Some(h) = hint {
        row = row.child(
            div()
                .text_xs()
                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                .child(h),
        );
    }
    row
}

pub fn empty_state_card(title: impl Into<SharedString>, subtitle: impl Into<SharedString>) -> Div {
    div()
        .w_full()
        .p_6()
        .rounded_2xl()
        .bg(rgba(GTV_SURFACE_RGBA))
        .border_1()
        .border_color(rgba(0xFFFF_FF14))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .child(
            div()
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                .child(title.into()),
        )
        .child(
            div()
                .text_sm()
                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                .child(subtitle.into()),
        )
}

/// 极简矢量旋转圆环加载指示器（浅灰半透明圆环轨道 + 纯白高亮旋转弧线）
pub fn loading_ring_spinner(size_px: f32, stroke_px: f32, phase_rad: f32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let cx = f32::from(bounds.origin.x) + w * 0.5;
            let cy = f32::from(bounds.origin.y) + h * 0.5;
            let r = (w.min(h) * 0.5 - stroke_px * 0.6).max(2.0);

            // 1. 浅灰半透明完整圆环轨道
            let mut track = PathBuilder::stroke(px(stroke_px));
            track.move_to(point(px(cx + r), px(cy)));
            track.arc_to(
                point(px(r), px(r)),
                px(0.),
                false,
                true,
                point(px(cx - r), px(cy)),
            );
            track.arc_to(
                point(px(r), px(r)),
                px(0.),
                false,
                true,
                point(px(cx + r), px(cy)),
            );
            track.close();
            if let Ok(path) = track.build() {
                window.paint_path(path, rgba(0xFFFF_FF3C));
            }

            // 2. 纯白高亮旋转弧线（弧长 85°，从 12 点钟方向顺时针旋转）
            let start_a = -std::f32::consts::FRAC_PI_2 + phase_rad;
            let end_a = start_a + 85.0_f32.to_radians();
            let p0 = point(px(cx + r * start_a.cos()), px(cy + r * start_a.sin()));
            let p1 = point(px(cx + r * end_a.cos()), px(cy + r * end_a.sin()));
            let mut arc = PathBuilder::stroke(px(stroke_px));
            arc.move_to(p0);
            arc.arc_to(point(px(r), px(r)), px(0.), false, true, p1);
            if let Ok(path) = arc.build() {
                window.paint_path(path, rgba(0xFFFF_FFFF));
            }
        },
    )
    .w(px(size_px))
    .h(px(size_px))
}

/// Google TV 极简全页加载视图（柔和氛围微光 + 居中纯粹旋转圆环）
pub fn cinematic_loading_view(ambient_glow_rgba: u32, spin_phase: f32) -> Div {
    div()
        .relative()
        .size_full()
        .overflow_hidden()
        .bg(rgba(CANVAS_BG_RGBA))
        .child(
            div()
                .absolute()
                .inset_0()
                .bg(linear_gradient(
                    135.0,
                    linear_color_stop(rgba(ambient_glow_rgba), 0.0),
                    linear_color_stop(rgba(0x0E0F_1200), 0.65),
                )),
        )
        .child(
            div()
                .relative()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(loading_ring_spinner(34.0, 3.0, spin_phase)),
        )
}
