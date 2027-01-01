use std::collections::HashSet;
use std::time::Instant;

use beaver_core::{DetailTitleStyle, MediaItem, MediaKind, MediaLibrary, SeriesClickAction};
use beaver_ui_kit::{
    CANVAS_BG_RGBA, GTV_TEXT_PRIMARY_RGBA, GTV_TEXT_SECONDARY_RGBA, cinematic_loading_view,
    default_backdrop_placeholder, empty_state_card, fallback_palette_for_title,
    featured_backdrop_card, floating_circle_btn, gtv_primary_pill_btn, gtv_secondary_pill_btn,
    poster_card, resume_backdrop_card, shimmer_light_overlay,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    h_flex,
    scroll::{Scrollbar, ScrollbarMode},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::app_ui::BeaverAppView;
use crate::motion::{HeroDragOutcome, ScrollAxis};
use crate::state::AppServices;

/// 渲染单个纯正 Google TV 锐利高清 Hero 背景层（10% 出血 + 纵深视差，无高斯模糊）
fn render_hero_bg_layer(
    item: &MediaItem,
    bg_x: f32,
    bg_opacity: f32,
    vw: f32,
    hero_height: f32,
    parallax_y: f32,
    shimmer_phase: f32,
    services: &AppServices,
) -> AnyElement {
    let hero_url = item
        .backdrop_url
        .as_deref()
        .or(item.poster_url.as_deref());
    let (sharp_path, _) = services.fetch_image(hero_url, &item.server_id, true);
    let overscan = vw * 0.10;

    let inner = if let Some(path) = sharp_path {
        img(path)
            .size_full()
            .object_fit(ObjectFit::Cover)
            .into_any_element()
    } else {
        let mut ph = div().relative().size_full().overflow_hidden().child(
            img(default_backdrop_placeholder())
                .size_full()
                .object_fit(ObjectFit::Cover),
        );
        if services.is_image_loading(hero_url) {
            ph = ph.child(shimmer_light_overlay(shimmer_phase));
        }
        ph.into_any_element()
    };

    div()
        .absolute()
        .top(px(parallax_y))
        .left(px(-overscan + bg_x))
        .w(px(vw + overscan * 2.0))
        .h(px(hero_height))
        .opacity(bg_opacity.clamp(0.0, 1.0))
        .child(inner)
        .into_any_element()
}

/// 渲染 Google TV Hero 左下角动态文字层（仅片名/Logo、评分年份标签与简介随切换滑动与淡入淡出）
fn render_hero_meta_layer(
    item: &MediaItem,
    meta_x: f32,
    meta_opacity: f32,
    prefer_logo: bool,
    services: &AppServices,
) -> AnyElement {
    let (logo_path, _) = if prefer_logo {
        services.fetch_image(item.logo_url.as_deref(), &item.server_id, false)
    } else {
        (None, None)
    };
    let meta_genre = if item.genres.is_empty() {
        item.kind.display_name().to_string()
    } else {
        item.genres
            .iter()
            .take(2)
            .cloned()
            .collect::<Vec<_>>()
            .join("/")
    };

    let title_or_logo = if let Some(lp) = logo_path {
        div()
            .max_w(px(380.))
            .h(px(110.))
            .flex()
            .items_end()
            .child(
                img(lp)
                    .max_w(px(380.))
                    .max_h(px(110.))
                    .object_fit(ObjectFit::Contain),
            )
            .into_any_element()
    } else {
        div()
            .max_w(px(640.))
            .text_3xl()
            .font_weight(FontWeight::BOLD)
            .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
            .child(item.title.clone())
            .into_any_element()
    };

    v_flex()
        .absolute()
        .left(px(48.0 + meta_x))
        .bottom(px(112.))
        .max_w(px(660.))
        .gap_3()
        .opacity(meta_opacity.clamp(0.0, 1.0))
        .child(title_or_logo)
        .child(
            h_flex()
                .gap_3()
                .items_center()
                .flex_wrap()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgba(0xE8EA_EDF2))
                .when_some(item.community_rating.filter(|&r| r > 0.0), |d, r| {
                    d.child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgba(0xFBBF_24FF))
                            .child(IconName::StarFill)
                            .child(format!("{r:.1}")),
                    )
                })
                .when_some(
                    item.official_rating
                        .clone()
                        .filter(|s| !s.trim().is_empty()),
                    |d, rating| d.child(rating),
                )
                .when_some(item.year, |d, y| d.child(y.to_string()))
                .child(meta_genre)
                .when_some(item.resolution_tag.clone(), |d, tag| {
                    d.child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(5.))
                            .bg(rgba(0xFFFF_FF18))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                            .child(tag),
                    )
                }),
        )
        .child(
            div()
                .text_sm()
                .line_clamp(2)
                .text_color(rgba(0xE8EA_EDDC))
                .child(item.overview.clone()),
        )
        .into_any_element()
}

/// 渲染 Google TV「为你推荐」/「聚合」首页：全锐利高清剧照 Hero + 动态环境光 + 混排横排行
pub fn render_home(
    view: &mut BeaverAppView,
    _aggregate_mode: bool,
    window: &mut Window,
    cx: &mut Context<BeaverAppView>,
) -> impl IntoElement {
    let feed = std::sync::Arc::clone(&view.home_feed);

    // 无服务器时的引导页
    if view.servers.is_empty() {
        return v_flex()
            .size_full()
            .bg(rgba(CANVAS_BG_RGBA))
            .pt(px(96.))
            .px(px(44.))
            .gap_5()
            .child(
                empty_state_card(
                    "欢迎使用 Beaver 影院客户端",
                    "连接 Emby / Jellyfin / 飞牛影视，体验 Google TV 沉浸式锐利剧照与丝滑混排浏览。",
                )
                .child(
                    h_flex().gap_3().pt_3().child(
                        gtv_primary_pill_btn("guide-add-srv", IconName::Server, "添加媒体服务器")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_add_server_modal(window, cx);
                            })),
                    ),
                ),
            )
            .into_any_element();
    }

    // 切换首页时，若尚无目标视图数据则先展示沉浸式加载页，避免半成品闪现
    let waiting_home = view.home_loading
        && view.home_feed.banners.is_empty()
        && view.home_feed.latest_by_library.is_empty();
    if waiting_home {
        return cinematic_loading_view(0x4C6E_F528, view.current_spin_phase()).into_any_element();
    }

    let vw = f32::from(window.viewport_size().width).max(640.0);
    let vh = f32::from(window.viewport_size().height).max(600.0);
    // Google TV Hero 比例：约占视口 68%
    let hero_height = (vh * 0.68).clamp(470.0, 640.0);

    let page_handle = view.scroll_handle_for("page:home");
    let page_wheel_handle = page_handle.clone();
    // 垂直滚动时的背景纵深视差（0.70x 相对页面滚动速度 → 向下补偿 0.30x）
    let raw_scroll_y = (-f32::from(page_handle.offset().y)).max(0.0);
    let scrolled_y = raw_scroll_y.clamp(0.0, hero_height);
    let parallax_y = scrolled_y * 0.30;
    let vis_top = raw_scroll_y - 520.0;
    let vis_bottom = raw_scroll_y + vh + 640.0;
    let hero_offscreen = raw_scroll_y > hero_height + 240.0;

    let filter_tokens = view.app_settings.recommend_filter_tokens();
    let matches_filter = |item: &MediaItem| -> bool {
        if filter_tokens.is_empty() {
            return false;
        }
        let rating = item
            .official_rating
            .as_deref()
            .unwrap_or_default()
            .to_lowercase();
        let title_low = item.title.to_lowercase();
        filter_tokens.iter().any(|tok| {
            rating == *tok
                || title_low.contains(tok.as_str())
                || item.genres.iter().any(|g| g.to_lowercase().contains(tok.as_str()))
        })
    };
    let filtered_banners: Vec<MediaItem> = feed
        .banners
        .iter()
        .filter(|i| !matches_filter(i))
        .cloned()
        .collect();
    let banners = if filtered_banners.is_empty() {
        &feed.banners
    } else {
        &filtered_banners
    };
    let prefer_logo = view.app_settings.detail_title_style == DetailTitleStyle::PreferLogo;
    let play_series_on_click = view.app_settings.series_click_action == SeriesClickAction::Play;
    let banner_count = banners.len();
    let active_idx = if banner_count > 0 {
        view.banner_index % banner_count
    } else {
        0
    };

    let now = Instant::now();
    let shimmer_phase = view.current_shimmer_phase();
    let hero_frame = view.hero_motion.sample(active_idx, banner_count, vw, now);

    let hero_el = if banner_count > 0 && hero_offscreen {
        // Hero 已完全滑出视口缓冲外：仅保留等高占位，跳过图片预热与全子树重排
        div()
            .w_full()
            .h(px(hero_height))
            .flex_shrink_0()
            .bg(rgba(CANVAS_BG_RGBA))
            .into_any_element()
    } else if banner_count > 0 {
        // 预热前后相邻 Hero 图并提取色板，保证滑动与切换零闪烁
        if banner_count > 1 {
            let next_item = &banners[(active_idx + 1) % banner_count];
            let prev_item = &banners[(active_idx + banner_count - 1) % banner_count];
            let next_url = next_item
                .backdrop_url
                .as_deref()
                .or(next_item.poster_url.as_deref());
            let prev_url = prev_item
                .backdrop_url
                .as_deref()
                .or(prev_item.poster_url.as_deref());
            let _ = view.services.fetch_image(next_url, &next_item.server_id, true);
            let _ = view.services.fetch_image(prev_url, &prev_item.server_id, true);
        }

        let primary_item = &banners[hero_frame.primary_index % banner_count];
        let primary_hero_url = primary_item
            .backdrop_url
            .as_deref()
            .or(primary_item.poster_url.as_deref());
        let (_, primary_pal_opt) =
            view.services
                .fetch_image(primary_hero_url, &primary_item.server_id, true);
        let ambient_pal =
            primary_pal_opt.unwrap_or_else(|| fallback_palette_for_title(&primary_item.title));

        let secondary_slide = hero_frame
            .secondary
            .map(|sec| (sec, &banners[sec.index % banner_count]));

        let hero_click_item = banners[active_idx].clone();
        let dot_transition = hero_frame.dot_transition;

        // 底部横条式轮播指示器（动态平滑宽度/透明度过渡，加大垂直热区并遮挡穿透）
        let dots = h_flex()
            .gap_1()
            .items_center()
            .occlude()
            .children((0..banner_count).map(|i| {
                let weight = match dot_transition {
                    Some((from, to, p)) if from != to => {
                        if i == to {
                            p.clamp(0.0, 1.0)
                        } else if i == from {
                            (1.0 - p).clamp(0.0, 1.0)
                        } else {
                            0.0
                        }
                    }
                    _ => {
                        if i == active_idx {
                            1.0
                        } else {
                            0.0
                        }
                    }
                };
                let bar_w = 14.0 + 14.0 * weight;
                let alpha = (0x48 as f32 + (0xFF - 0x48) as f32 * weight).round() as u32;
                let bar_color = rgba(0xF1F3_F400 | alpha.min(0xFF));

                div()
                    .id(ElementId::Name(format!("hero-dot-{i}").into()))
                    .py_2()
                    .px_0p5()
                    .cursor_pointer()
                    .occlude()
                    .hover(|s| s.opacity(0.85))
                    .child(div().w(px(bar_w)).h(px(3.)).rounded_full().bg(bar_color))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let count = this.hero_banner_count().max(1);
                        let cur = this.banner_index % count;
                        if i != cur {
                            let dir = if i > cur { 1 } else { -1 };
                            this.switch_banner_to(i, dir, cx);
                        } else {
                            this.reset_banner_timer();
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }))
            }));

        let primary_bg = render_hero_bg_layer(
            primary_item,
            hero_frame.primary_bg_x,
            hero_frame.primary_bg_opacity,
            vw,
            hero_height,
            parallax_y,
            shimmer_phase,
            &view.services,
        );
        let secondary_bg_below = secondary_slide
            .filter(|(s, _)| !s.above_primary)
            .map(|(s, item)| {
                render_hero_bg_layer(
                    item,
                    s.bg_x,
                    s.bg_opacity,
                    vw,
                    hero_height,
                    parallax_y,
                    shimmer_phase,
                    &view.services,
                )
            });
        let secondary_bg_above = secondary_slide
            .filter(|(s, _)| s.above_primary)
            .map(|(s, item)| {
                render_hero_bg_layer(
                    item,
                    s.bg_x,
                    s.bg_opacity,
                    vw,
                    hero_height,
                    parallax_y,
                    shimmer_phase,
                    &view.services,
                )
            });

        let secondary_meta = secondary_slide
            .filter(|(s, _)| s.meta_opacity > 0.01)
            .map(|(s, item)| {
                render_hero_meta_layer(item, s.meta_x, s.meta_opacity, prefer_logo, &view.services)
            });
        let primary_meta = (hero_frame.primary_meta_opacity > 0.01).then(|| {
            render_hero_meta_layer(
                primary_item,
                hero_frame.primary_meta_x,
                hero_frame.primary_meta_opacity,
                prefer_logo,
                &view.services,
            )
        });

        let static_play_item = banners[active_idx].clone();
        let static_detail_item = banners[active_idx].clone();
        let static_actions = h_flex()
            .absolute()
            .left(px(48.))
            .bottom(px(56.))
            .gap_3()
            .items_center()
            .child(
                gtv_primary_pill_btn("hero-play-btn", IconName::Play, "立即播放")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.launch_item_playback(static_play_item.clone(), None, cx);
                    })),
            )
            .child(
                gtv_secondary_pill_btn("hero-detail-btn", IconName::Info, "查看详情")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_detail(static_detail_item.clone(), cx);
                    })),
            );

        div()
            .id("hero-stage")
            .relative()
            .w_full()
            .h(px(hero_height))
            .flex_shrink_0()
            .overflow_hidden()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.hero_motion
                        .begin_drag(f32::from(ev.position.x), Instant::now());
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                if !this.hero_motion.is_dragging() {
                    return;
                }
                let now = Instant::now();
                let x = f32::from(ev.position.x);
                if ev.pressed_button == Some(MouseButton::Left) {
                    this.hero_motion.update_drag(x, now);
                } else {
                    let count = this.hero_banner_count();
                    let vw = f32::from(window.viewport_size().width).max(640.0);
                    let outcome = this
                        .hero_motion
                        .end_drag(x, count, this.banner_index, vw, now);
                    if let HeroDragOutcome::Switched(next) = outcome {
                        this.banner_index = next;
                        this.reset_banner_timer();
                    }
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseUpEvent, window, cx| {
                    if !this.hero_motion.is_dragging() {
                        return;
                    }
                    let count = this.hero_banner_count();
                    let vw = f32::from(window.viewport_size().width).max(640.0);
                    let outcome = this.hero_motion.end_drag(
                        f32::from(ev.position.x),
                        count,
                        this.banner_index,
                        vw,
                        Instant::now(),
                    );
                    match outcome {
                        HeroDragOutcome::Clicked => {
                            if this.server_menu_open {
                                this.server_menu_open = false;
                                cx.notify();
                            } else {
                                this.open_detail(hero_click_item.clone(), cx);
                            }
                        }
                        HeroDragOutcome::Switched(next) => {
                            this.banner_index = next;
                            this.reset_banner_timer();
                            cx.notify();
                        }
                        HeroDragOutcome::SnappedBack => {
                            cx.notify();
                        }
                    }
                    cx.stop_propagation();
                }),
            )
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, cx| {
                let delta = ev.delta.pixel_delta(window.line_height());
                let dx = f32::from(delta.x);
                let dy = f32::from(delta.y);
                if dx.abs() > dy.abs() && dx.abs() > 0.5 {
                    let count = this.hero_banner_count();
                    if count > 1
                        && let Some(dir) = this.hero_motion.push_wheel_x(dx, Instant::now())
                    {
                        let next = (this.banner_index as isize + dir as isize)
                            .rem_euclid(count as isize) as usize;
                        this.switch_banner_to(next, dir, cx);
                    }
                    cx.stop_propagation();
                }
            }))
            // 1. 纯正 Google TV 锐利高清背景层（无模糊，10% 出血 + 纵深视差）
            .children(secondary_bg_below)
            .child(primary_bg)
            .children(secondary_bg_above)
            // 3. 克制的动态环境氛围光（随当前 Hero 主色微染左侧过渡区）
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(relative(0.62))
                    .bg(linear_gradient(
                        90.0,
                        linear_color_stop(rgba(ambient_pal.ambient_glow_rgba), 0.0),
                        linear_color_stop(rgba(0x0E0F_1200), 1.0),
                    )),
            )
            // 4. 左侧深炭黑宽幅暗角（保证片名、简介与纯白按钮高对比度）
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(relative(0.58))
                    .bg(linear_gradient(
                        90.0,
                        linear_color_stop(rgba(0x0E0F_12E6), 0.0),
                        linear_color_stop(rgba(0x0E0F_1200), 1.0),
                    )),
            )
            // 5. 底部柔和渐隐无缝融入 #0E0F12 画布
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(-2.))
                    .h(relative(0.48))
                    .bg(linear_gradient(
                        180.0,
                        linear_color_stop(rgba(0x0E0F_1200), 0.0),
                        linear_color_stop(rgba(CANVAS_BG_RGBA), 1.0),
                    )),
            )
            // 6. 左下角动态文字层（仅文字参与切换）+ 固定操作按钮层（位置与透明度始终静止）
            .children(secondary_meta)
            .children(primary_meta)
            .child(static_actions)
            // 7. 底部居中动态轮播指示条
            .when(banner_count > 1, |d| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(px(20.))
                        .flex()
                        .justify_center()
                        .child(dots),
                )
            })
            .into_any_element()
    } else {
        div()
            .w_full()
            .h(px(90.))
            .bg(rgba(CANVAS_BG_RGBA))
            .into_any_element()
    };

    // 下滑混排 Google TV 横向内容区（无底部灰条，悬停 2px 亮白 Focus Ring）
    let mut rows_col = v_flex()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .overflow_x_hidden()
        .pb(px(48.))
        .gap_7()
        .bg(rgba(CANVAS_BG_RGBA));

    for warn in &feed.warnings {
        rows_col = rows_col.child(
            div().w_full().px(px(40.)).child(
                div()
                    .w_full()
                    .px_3()
                    .py_2()
                    .rounded_xl()
                    .bg(rgba(0xF59E_0B20))
                    .border_1()
                    .border_color(rgba(0xF59E_0B44))
                    .text_xs()
                    .text_color(rgba(0xFDE6_8AFF))
                    .child(warn.clone()),
            ),
        );
    }

    // 首页纵向视口虚拟化参数（固定行高避免占位切换引起总滚动高度抖动）
    const ROW_GAP: f32 = 28.0;
    const RESUME_ROW_H: f32 = 262.0;
    const FEATURED_ROW_H: f32 = 276.0;
    const LIBRARY_ROW_H: f32 = 358.0;
    let hero_total_h = if banner_count > 0 { hero_height } else { 90.0 };
    let warnings_h = if feed.warnings.is_empty() {
        0.0
    } else {
        feed.warnings.len() as f32 * (38.0 + ROW_GAP)
    };
    let mut cursor_y = hero_total_h + warnings_h;

    // 1. 「继续观看」16:9 大横卡
    if !view.app_settings.hide_continue_watching && !feed.resume_items.is_empty() {
        let row_top = cursor_y;
        let row_bottom = row_top + RESUME_ROW_H;
        cursor_y = row_bottom + ROW_GAP;
        if row_bottom < vis_top || row_top > vis_bottom {
            rows_col = rows_col.child(div().w_full().h(px(RESUME_ROW_H)).flex_shrink_0());
        } else {
        let resume_handle = view.scroll_handle_for("row:resume");
        let resume_wheel_h = resume_handle.clone();
        let resume_left_h = resume_handle.clone();
        let resume_right_h = resume_handle.clone();
        let resume_cur_x = f32::from(resume_handle.offset().x);
        let resume_max_x = f32::from(resume_handle.max_offset().x).max(0.0);

        let mut cards_inner = h_flex()
            .flex_shrink_0()
            .items_start()
            .px(px(40.))
            .gap(px(16.))
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, cx| {
                match ev.delta {
                    ScrollDelta::Lines(lines) => {
                        if lines.x.abs() > 0.01 {
                            let px_dx = f32::from(ev.delta.pixel_delta(window.line_height()).x);
                            this.smooth_scroll.add_delta(
                                "row:resume",
                                &resume_wheel_h,
                                ScrollAxis::Horizontal,
                                px_dx * 2.4,
                                11.5,
                            );
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }
                    ScrollDelta::Pixels(_) => {
                        this.smooth_scroll.cancel("row:resume");
                    }
                }
            }));

        for (i, item) in feed.resume_items.iter().enumerate() {
            let img_url = item
                .backdrop_url
                .as_deref()
                .or_else(|| item.episode_still_url())
                .or(item.poster_url.as_deref());
            let (img_path, _) = view.services.fetch_image(img_url, &item.server_id, false);
            let card_shimmer = if img_path.is_none() && view.services.is_image_loading(img_url) {
                Some(shimmer_phase)
            } else {
                None
            };
            let item_c: MediaItem = item.clone();
            cards_inner = cards_inner.child(
                resume_backdrop_card(
                    ElementId::Name(format!("resume-{i}-{}", item.id).into()),
                    item,
                    img_path,
                    card_shimmer,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if play_series_on_click && item_c.kind == MediaKind::Series {
                        this.launch_item_playback(item_c.clone(), None, cx);
                    } else {
                        this.open_detail(item_c.clone(), cx);
                    }
                })),
            );
        }

        let cards = div()
            .id("resume-hscroll")
            .flex()
            .flex_row()
            .items_start()
            .w_full()
            .min_w_0()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&resume_handle)
            .pt(px(2.))
            .pb(px(4.))
            .child(cards_inner);

        let show_resume_arrows = resume_max_x > 2.0 || feed.resume_items.len() >= 3;
        let resume_at_left = resume_cur_x >= -1.0;
        let resume_at_right = resume_max_x > 2.0 && resume_cur_x <= -(resume_max_x - 1.0);

        rows_col = rows_col.child(
            v_flex()
                .w_full()
                .h(px(RESUME_ROW_H))
                .min_w_0()
                .flex_shrink_0()
                .gap_2p5()
                .child(
                    div()
                        .px(px(40.))
                        .text_lg()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                        .child("继续观看"),
                )
                .child(
                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .child(cards)
                        .when(show_resume_arrows && !resume_at_left, |d| {
                            d.child(
                                floating_circle_btn("resume-left", 32.0)
                                    .absolute()
                                    .left(px(14.))
                                    .top(px(68.))
                                    .child(IconName::ChevronLeft)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.smooth_scroll.add_delta(
                                            "row:resume",
                                            &resume_left_h,
                                            ScrollAxis::Horizontal,
                                            580.0,
                                            11.5,
                                        );
                                        cx.stop_propagation();
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(show_resume_arrows && !resume_at_right, |d| {
                            d.child(
                                floating_circle_btn("resume-right", 32.0)
                                    .absolute()
                                    .right(px(14.))
                                    .top(px(68.))
                                    .child(IconName::ChevronRight)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.smooth_scroll.add_delta(
                                            "row:resume",
                                            &resume_right_h,
                                            ScrollAxis::Horizontal,
                                            -580.0,
                                            11.5,
                                        );
                                        cx.stop_propagation();
                                        cx.notify();
                                    })),
                            )
                        }),
                ),
        );
        }
    }

    // 2. 「为你精选」16:9 Google TV 招牌精选大横卡（去重聚合最多 10 部，遵守每日推荐过滤）
    let mut featured_items: Vec<MediaItem> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    for item in banners
        .iter()
        .chain(feed.latest_by_library.iter().flat_map(|(_, list)| list.iter()))
    {
        if !matches_filter(item) && seen_ids.insert(item.id.clone()) {
            featured_items.push(item.clone());
            if featured_items.len() >= 10 {
                break;
            }
        }
    }

    if !view.app_settings.hide_daily_recommend && !featured_items.is_empty() {
        let row_top = cursor_y;
        let row_bottom = row_top + FEATURED_ROW_H;
        cursor_y = row_bottom + ROW_GAP;
        if row_bottom < vis_top || row_top > vis_bottom {
            rows_col = rows_col.child(div().w_full().h(px(FEATURED_ROW_H)).flex_shrink_0());
        } else {
        let feat_handle = view.scroll_handle_for("row:featured");
        let feat_wheel_h = feat_handle.clone();
        let feat_left_h = feat_handle.clone();
        let feat_right_h = feat_handle.clone();
        let feat_cur_x = f32::from(feat_handle.offset().x);
        let feat_max_x = f32::from(feat_handle.max_offset().x).max(0.0);

        let mut cards_inner = h_flex()
            .flex_shrink_0()
            .items_start()
            .px(px(40.))
            .gap(px(16.))
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, cx| {
                match ev.delta {
                    ScrollDelta::Lines(lines) => {
                        if lines.x.abs() > 0.01 {
                            let px_dx = f32::from(ev.delta.pixel_delta(window.line_height()).x);
                            this.smooth_scroll.add_delta(
                                "row:featured",
                                &feat_wheel_h,
                                ScrollAxis::Horizontal,
                                px_dx * 2.4,
                                11.5,
                            );
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }
                    ScrollDelta::Pixels(_) => {
                        this.smooth_scroll.cancel("row:featured");
                    }
                }
            }));

        for (i, item) in featured_items.iter().enumerate() {
            let img_url = item.backdrop_url.as_deref().or(item.poster_url.as_deref());
            let (img_path, _) = view.services.fetch_image(img_url, &item.server_id, false);
            let card_shimmer = if img_path.is_none() && view.services.is_image_loading(img_url) {
                Some(shimmer_phase)
            } else {
                None
            };
            let item_c = item.clone();
            cards_inner = cards_inner.child(
                featured_backdrop_card(
                    ElementId::Name(format!("feat-{i}-{}", item.id).into()),
                    item,
                    img_path,
                    card_shimmer,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if play_series_on_click && item_c.kind == MediaKind::Series {
                        this.launch_item_playback(item_c.clone(), None, cx);
                    } else {
                        this.open_detail(item_c.clone(), cx);
                    }
                })),
            );
        }

        let cards = div()
            .id("featured-hscroll")
            .flex()
            .flex_row()
            .items_start()
            .w_full()
            .min_w_0()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&feat_handle)
            .pt(px(2.))
            .pb(px(4.))
            .child(cards_inner);

        let show_feat_arrows = feat_max_x > 2.0 || featured_items.len() >= 3;
        let feat_at_left = feat_cur_x >= -1.0;
        let feat_at_right = feat_max_x > 2.0 && feat_cur_x <= -(feat_max_x - 1.0);

        rows_col = rows_col.child(
            v_flex()
                .w_full()
                .h(px(FEATURED_ROW_H))
                .min_w_0()
                .flex_shrink_0()
                .gap_2p5()
                .child(
                    div()
                        .px(px(40.))
                        .text_lg()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                        .child("为你精选"),
                )
                .child(
                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .child(cards)
                        .when(show_feat_arrows && !feat_at_left, |d| {
                            d.child(
                                floating_circle_btn("feat-left", 32.0)
                                    .absolute()
                                    .left(px(14.))
                                    .top(px(74.))
                                    .child(IconName::ChevronLeft)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.smooth_scroll.add_delta(
                                            "row:featured",
                                            &feat_left_h,
                                            ScrollAxis::Horizontal,
                                            620.0,
                                            11.5,
                                        );
                                        cx.stop_propagation();
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(show_feat_arrows && !feat_at_right, |d| {
                            d.child(
                                floating_circle_btn("feat-right", 32.0)
                                    .absolute()
                                    .right(px(14.))
                                    .top(px(74.))
                                    .child(IconName::ChevronRight)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.smooth_scroll.add_delta(
                                            "row:featured",
                                            &feat_right_h,
                                            ScrollAxis::Horizontal,
                                            -620.0,
                                            11.5,
                                        );
                                        cx.stop_propagation();
                                        cx.notify();
                                    })),
                            )
                        }),
                ),
        );
        }
    }

    // 3. 各类型分类横排行（2:3 大圆角竖海报 + 2px 亮白 Focus Ring）
    let empty_libs: Vec<(MediaLibrary, Vec<MediaItem>)> = Vec::new();
    let visible_libs = if view.app_settings.hide_library_rows {
        &empty_libs
    } else {
        &feed.latest_by_library
    };
    for (lib, items) in visible_libs {
        let row_top = cursor_y;
        let row_bottom = row_top + LIBRARY_ROW_H;
        cursor_y = row_bottom + ROW_GAP;
        if row_bottom < vis_top || row_top > vis_bottom {
            rows_col = rows_col.child(div().w_full().h(px(LIBRARY_ROW_H)).flex_shrink_0());
            continue;
        }
        let row_key = format!("row:{}", lib.id);
        let handle = view.scroll_handle_for(&row_key);
        let handle_wheel = handle.clone();
        let handle_l = handle.clone();
        let handle_r = handle.clone();
        let row_key_w = row_key.clone();
        let row_key_l = row_key.clone();
        let row_key_r = row_key.clone();
        let cur_x = f32::from(handle.offset().x);
        let max_x = f32::from(handle.max_offset().x).max(0.0);
        let lib_c: MediaLibrary = lib.clone();

        let mut cards_inner = h_flex()
            .flex_shrink_0()
            .items_start()
            .px(px(40.))
            .gap(px(14.))
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, cx| {
                match ev.delta {
                    ScrollDelta::Lines(lines) => {
                        if lines.x.abs() > 0.01 {
                            let px_dx = f32::from(ev.delta.pixel_delta(window.line_height()).x);
                            this.smooth_scroll.add_delta(
                                &row_key_w,
                                &handle_wheel,
                                ScrollAxis::Horizontal,
                                px_dx * 2.4,
                                11.5,
                            );
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }
                    ScrollDelta::Pixels(_) => {
                        this.smooth_scroll.cancel(&row_key_w);
                    }
                }
            }));

        for (i, item) in items.iter().enumerate() {
            let (poster_path, _) =
                view.services
                    .fetch_image(item.poster_url.as_deref(), &item.server_id, false);
            let card_shimmer = if poster_path.is_none()
                && view.services.is_image_loading(item.poster_url.as_deref())
            {
                Some(shimmer_phase)
            } else {
                None
            };
            let item_c = item.clone();
            cards_inner = cards_inner.child(
                poster_card(
                    ElementId::Name(format!("cat-{}-{i}-{}", lib.id, item.id).into()),
                    item,
                    poster_path,
                    card_shimmer,
                    168.0,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if play_series_on_click && item_c.kind == MediaKind::Series {
                        this.launch_item_playback(item_c.clone(), None, cx);
                    } else {
                        this.open_detail(item_c.clone(), cx);
                    }
                })),
            );
        }

        let cards = div()
            .id(ElementId::Name(format!("cat-scroll-{}", lib.id).into()))
            .flex()
            .flex_row()
            .items_start()
            .w_full()
            .min_w_0()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&handle)
            .pt(px(2.))
            .pb(px(4.))
            .child(cards_inner);

        let header = h_flex()
            .id(ElementId::Name(format!("cat-hdr-{}", lib.id).into()))
            .gap_1()
            .items_center()
            .cursor_pointer()
            .hover(|s| s.opacity(0.85))
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                    .child(lib.name.clone()),
            )
            .child(
                div()
                    .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                    .child(IconName::ChevronRight),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_library(
                    lib_c.server_id.clone(),
                    lib_c.id.clone(),
                    lib_c.name.clone(),
                    cx,
                );
            }));

        let show_arrows = max_x > 2.0 || items.len() >= 4;
        let at_left = cur_x >= -1.0;
        let at_right = max_x > 2.0 && cur_x <= -(max_x - 1.0);

        rows_col = rows_col.child(
            v_flex()
                .w_full()
                .h(px(LIBRARY_ROW_H))
                .min_w_0()
                .flex_shrink_0()
                .gap_2p5()
                .child(div().w_full().px(px(40.)).flex().items_center().child(header))
                .child(
                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .child(cards)
                        .when(show_arrows && !at_left, |d| {
                            d.child(
                                floating_circle_btn(
                                    ElementId::Name(format!("cat-left-{}", lib.id).into()),
                                    32.0,
                                )
                                .absolute()
                                .left(px(14.))
                                .top(px(118.))
                                .child(IconName::ChevronLeft)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.smooth_scroll.add_delta(
                                        &row_key_l,
                                        &handle_l,
                                        ScrollAxis::Horizontal,
                                        580.0,
                                        11.5,
                                    );
                                    cx.stop_propagation();
                                    cx.notify();
                                })),
                            )
                        })
                        .when(show_arrows && !at_right, |d| {
                            d.child(
                                floating_circle_btn(
                                    ElementId::Name(format!("cat-right-{}", lib.id).into()),
                                    32.0,
                                )
                                .absolute()
                                .right(px(14.))
                                .top(px(118.))
                                .child(IconName::ChevronRight)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.smooth_scroll.add_delta(
                                        &row_key_r,
                                        &handle_r,
                                        ScrollAxis::Horizontal,
                                        -580.0,
                                        11.5,
                                    );
                                    cx.stop_propagation();
                                    cx.notify();
                                })),
                            )
                        }),
                ),
        );
    }

    // 外层整页垂直滚动：临界阻尼弹簧平滑滚动 + 右侧悬停竖向滚动条
    div()
        .relative()
        .size_full()
        .child(
            v_flex()
                .id("home-page-scroll")
                .size_full()
                .min_w_0()
                .overflow_y_scroll()
                .overflow_x_hidden()
                .restrict_scroll_to_axis()
                .track_scroll(&page_handle)
                .bg(rgba(CANVAS_BG_RGBA))
                .child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, cx| {
                            match ev.delta {
                                ScrollDelta::Lines(lines) => {
                                    if lines.y.abs() > 0.001 {
                                        let px_dy =
                                            f32::from(ev.delta.pixel_delta(window.line_height()).y);
                                        this.smooth_scroll.add_delta(
                                            "page:home",
                                            &page_wheel_handle,
                                            ScrollAxis::Vertical,
                                            px_dy * 1.9,
                                            13.0,
                                        );
                                        cx.stop_propagation();
                                        cx.notify();
                                    }
                                }
                                ScrollDelta::Pixels(_) => {
                                    this.smooth_scroll.cancel("page:home");
                                    cx.notify();
                                }
                            }
                        }))
                        .child(hero_el)
                        .child(rows_col),
                ),
        )
        .child(
            Scrollbar::vertical(&page_handle)
                .id("sb-home-page")
                .mode(ScrollbarMode::Hover),
        )
        .into_any_element()
}
