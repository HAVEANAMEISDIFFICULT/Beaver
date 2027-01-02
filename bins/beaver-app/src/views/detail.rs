use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

use beaver_core::{
    CastAvatarStyle, DetailTitleStyle, EpisodeBackdropStyle, MediaItem, MediaKind,
    MediaSourceInfo, MediaStreamInfo,
};
use beaver_ui_kit::{
    CANVAS_BG_RGBA, GTV_INK_DARK_RGBA, GTV_PILL_WHITE_RGBA, GTV_SURFACE_ALT_RGBA,
    GTV_TEXT_PRIMARY_RGBA, GTV_TEXT_SECONDARY_RGBA, chip_button, cinematic_loading_view,
    default_avatar_placeholder, default_backdrop_placeholder, default_poster_placeholder,
    fallback_palette_for_title, filled_red_heart_icon, floating_circle_btn, gtv_primary_pill_btn,
    gtv_secondary_pill_btn, poster_card, section_header, shimmer_light_overlay,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Icon, h_flex,
    scroll::{Scrollbar, ScrollbarMode},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::app_ui::BeaverAppView;
use crate::motion::ScrollAxis;

/// 格式化媒体文件大小（GB / MB）
fn format_size_bytes(bytes: u64) -> String {
    let gb = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    if gb >= 1.0 {
        format!("{gb:.1} GB")
    } else {
        let mb = bytes as f64 / (1024.0 * 1024.0);
        format!("{mb:.1} MB")
    }
}

/// 格式化章节时间码为 `HH:MM:SS`
fn fmt_hms(sec: f64) -> String {
    let total = sec.max(0.0).round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

/// 格式化中文时长（如 `23分4秒`、`1小时12分5秒`）
fn fmt_duration_cn(sec: f64) -> String {
    let total = sec.max(0.0).round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}小时{m}分{s}秒")
    } else if m > 0 {
        format!("{m}分{s}秒")
    } else {
        format!("{s}秒")
    }
}

/// 格式化流码率（Mbps / kbps）
fn fmt_stream_bitrate(bps: u64) -> String {
    if bps >= 1_000_000 {
        format!("{:.1} Mbps", bps as f64 / 1_000_000.0)
    } else {
        format!("{:.0} kbps", bps as f64 / 1_000.0)
    }
}

/// 格式化帧率（去除多余尾随零，如 `23.976025`、`24`）
fn fmt_frame_rate(fps: f32) -> String {
    let s = format!("{fps:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_string()
}

/// 媒体信息卡片内的单条「键: 值」行
fn media_kv_row(label: &'static str, value: String) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .gap_1()
        .items_start()
        .text_xs()
        .child(
            div()
                .flex_shrink_0()
                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                .child(format!("{label}:")),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                .child(value),
        )
}

/// 按显示宽度（ASCII 计 1，非 ASCII/中文计 2）截断文本并添加省略号
fn truncate_display_text(s: &str, max_units: usize) -> String {
    let trimmed = s.trim();
    let total_units: usize = trimmed
        .chars()
        .map(|c| if c.is_ascii() { 1 } else { 2 })
        .sum();
    if total_units <= max_units {
        return trimmed.to_string();
    }
    let budget = max_units.saturating_sub(3);
    let mut used = 0usize;
    let mut out = String::new();
    for ch in trimmed.chars() {
        let w = if ch.is_ascii() { 1 } else { 2 };
        if used + w > budget {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push_str("...");
    out
}

/// 格式化音轨/字幕流显示标题
fn format_stream_label(st: &MediaStreamInfo) -> String {
    let mut label = if !st.display_title.trim().is_empty() {
        st.display_title.trim().to_string()
    } else {
        let mut parts: Vec<String> = Vec::new();
        if let Some(lang) = st.language.as_deref().filter(|l| !l.trim().is_empty()) {
            parts.push(lang.trim().to_string());
        }
        if !st.codec.trim().is_empty() {
            parts.push(st.codec.trim().to_uppercase());
        }
        if let Some(t) = st.title.as_deref().filter(|t| !t.trim().is_empty()) {
            parts.push(t.trim().to_string());
        }
        let mut base = if parts.is_empty() {
            format!("{} #{}", st.kind, st.index)
        } else {
            parts.join(" ")
        };
        if st.is_default {
            base.push_str(" (默认)");
        }
        base
    };
    if st.is_external && !label.contains("外挂") {
        label.push_str(" [外挂]");
    }
    label
}

/// 拼装 HillsLite 风格的紧凑片源规格摘要（如 `1080p HEVC · 839 MB · 4.8 Mbps · MKV`）
fn format_source_spec_line(src: &MediaSourceInfo) -> String {
    let mut specs: Vec<String> = Vec::new();
    if let Some(vs) = src.streams.iter().find(|s| s.kind.eq_ignore_ascii_case("Video")) {
        let v_label = if !vs.display_title.trim().is_empty() {
            vs.display_title.trim().to_string()
        } else {
            vs.codec.trim().to_uppercase()
        };
        if !v_label.is_empty() {
            specs.push(v_label);
        }
    }
    if let Some(bytes) = src.size_bytes {
        specs.push(format_size_bytes(bytes));
    }
    if let Some(bps) = src.bitrate {
        specs.push(format!("{:.1} Mbps", bps as f64 / 1_000_000.0));
    }
    if !src.container.trim().is_empty() {
        specs.push(src.container.trim().to_uppercase());
    }
    if src.is_remote_strm {
        specs.push("STRM 直链".to_string());
    }
    specs.join(" · ")
}

#[derive(Clone)]
struct DetailDropdownOption {
    value: i32,
    label: String,
    subtitle: Option<String>,
}

/// HillsLite 风格毛玻璃胶囊悬浮下拉框（复用 `deferred + anchored` 与 80ms 防抖）
#[allow(clippy::too_many_arguments)]
fn detail_pill_dropdown(
    view: &BeaverAppView,
    key: &'static str,
    caption: &'static str,
    pill_width: f32,
    menu_width: f32,
    current_label: String,
    current_value: i32,
    options: Vec<DetailDropdownOption>,
    max_label_units: usize,
    on_select: Rc<dyn Fn(&mut BeaverAppView, i32, &mut Context<BeaverAppView>)>,
    cx: &mut Context<BeaverAppView>,
) -> impl IntoElement {
    let is_open = view.open_detail_dropdown == Some(key);
    let display_label = truncate_display_text(&current_label, max_label_units);

    let trigger = h_flex()
        .id(ElementId::Name(format!("detail-dd-{key}").into()))
        .w(px(pill_width))
        .h(px(38.))
        .px_4()
        .rounded_full()
        .bg(rgba(0x181B_22D8))
        .border_1()
        .border_color(if is_open {
            rgba(0xF1F3_F499)
        } else {
            rgba(0xFFFF_FF24)
        })
        .items_center()
        .justify_between()
        .gap_2p5()
        .flex_shrink_0()
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0x2327_32EC)).border_color(rgba(0xFFFF_FF48)))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                .child(display_label),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_color(rgba(0xE8EA_EDCC))
                .child(if is_open {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronDown
                }),
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let just_closed = matches!(
                    this.detail_dropdown_closed_at,
                    Some((closed_key, ts))
                        if closed_key == key && ts.elapsed() < Duration::from_millis(80)
                );
                if this.open_detail_dropdown == Some(key) {
                    this.open_detail_dropdown = None;
                    this.detail_dropdown_closed_at = None;
                    this.dropdown_motion.clear(&format!("detail:{key}"));
                } else if just_closed {
                    // 同一次按下已由 on_mouse_down_out 收起，防止再次展开
                    this.detail_dropdown_closed_at = None;
                } else {
                    this.open_detail_dropdown = Some(key);
                    this.detail_dropdown_closed_at = None;
                    this.dropdown_motion
                        .trigger(format!("detail:{key}"), Instant::now());
                }
                cx.notify();
            }),
        );

    let mut trigger_wrap = div().relative().flex_shrink_0().child(trigger);

    if is_open {
        let est_h = (options
            .iter()
            .map(|o| if o.subtitle.is_some() { 54.0 } else { 36.0 })
            .sum::<f32>()
            + 20.0)
            .clamp(64.0, 288.0);
        let anim = view
            .dropdown_motion
            .sample(&format!("detail:{key}"), Instant::now());
        let offset_y = anim.map(|(p, _)| 6.0 - 10.0 * (1.0 - p)).unwrap_or(6.0);

        let mut menu_list = v_flex()
            .id(ElementId::Name(format!("detail-dd-list-{key}").into()))
            .w_full()
            .max_h(px(268.))
            .overflow_y_scroll()
            .gap_1();

        for (idx, opt) in options.into_iter().enumerate() {
            let selected = opt.value == current_value;
            let on_sel = on_select.clone();
            let val = opt.value;
            let subtitle_color = if selected {
                rgba(0x2021_24AA)
            } else {
                rgba(GTV_TEXT_SECONDARY_RGBA)
            };

            let mut item = h_flex()
                .id(ElementId::Name(format!("detail-dd-opt-{key}-{idx}").into()))
                .w_full()
                .px_3p5()
                .py_2()
                .rounded_xl()
                .items_center()
                .justify_between()
                .gap_3()
                .cursor_pointer()
                .child(
                    v_flex()
                        .min_w_0()
                        .flex_1()
                        .gap_0p5()
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .text_xs()
                                .child(opt.label),
                        )
                        .when_some(opt.subtitle, |d, sub| {
                            d.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(subtitle_color)
                                    .child(sub),
                            )
                        }),
                );

            if selected {
                item = item
                    .bg(rgba(GTV_PILL_WHITE_RGBA))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgba(GTV_INK_DARK_RGBA))
                    .child(div().flex_shrink_0().child(IconName::Check));
            } else {
                item = item
                    .bg(rgba(0x0000_0000))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                    .hover(|s| s.bg(rgba(0xFFFF_FF14)));
            }

            item = item.on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.open_detail_dropdown = None;
                this.detail_dropdown_closed_at = None;
                this.dropdown_motion.clear(&format!("detail:{key}"));
                on_sel(this, val, cx);
            }));
            menu_list = menu_list.child(item);
        }

        let mut menu = v_flex()
            .id(ElementId::Name(format!("detail-dd-menu-{key}").into()))
            .w(px(menu_width))
            .p_1p5()
            .rounded_2xl()
            .overflow_hidden()
            .bg(rgba(0x1B1E_26FA))
            .border_1()
            .border_color(rgba(0xFFFF_FF28))
            .shadow_lg()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                if this.open_detail_dropdown == Some(key) {
                    this.open_detail_dropdown = None;
                    this.detail_dropdown_closed_at = Some((key, Instant::now()));
                    this.dropdown_motion.clear(&format!("detail:{key}"));
                    cx.notify();
                }
            }))
            .child(menu_list);

        if let Some((p, alpha)) = anim {
            menu = menu
                .max_h(px((est_h * (0.14 + 0.86 * p)).max(24.0)))
                .opacity(alpha);
        }

        trigger_wrap = trigger_wrap.child(
            div().absolute().right_0().bottom_0().w_0().h_0().child(
                deferred(
                    anchored()
                        .anchor(Anchor::TopRight)
                        .offset(point(px(0.), px(offset_y)))
                        .snap_to_window_with_margin(px(12.))
                        .child(menu),
                )
                .with_priority(20),
            ),
        );
    }

    v_flex()
        .gap_1p5()
        .flex_shrink_0()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgba(0xE8EA_EDCC))
                .child(caption),
        )
        .child(trigger_wrap)
}

/// 从首页聚合流中筛选最多 12 部相关推荐影片
fn collect_related_items(
    view: &BeaverAppView,
    current: &MediaItem,
    genres: &[String],
) -> Vec<MediaItem> {
    let genre_set: HashSet<&str> = genres.iter().map(String::as_str).collect();
    let mut pool: Vec<MediaItem> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert(current.id.clone());

    for (_, list) in &view.home_feed.latest_by_library {
        for cand in list {
            if seen.insert(cand.id.clone()) {
                pool.push(cand.clone());
            }
        }
    }
    for cand in &view.home_feed.banners {
        if seen.insert(cand.id.clone()) {
            pool.push(cand.clone());
        }
    }

    let mut same_genre: Vec<MediaItem> = Vec::new();
    let mut same_kind: Vec<MediaItem> = Vec::new();
    let mut others: Vec<MediaItem> = Vec::new();

    for cand in pool {
        let matches_genre =
            !genre_set.is_empty() && cand.genres.iter().any(|g| genre_set.contains(g.as_str()));
        if matches_genre {
            same_genre.push(cand);
        } else if cand.kind == current.kind {
            same_kind.push(cand);
        } else {
            others.push(cand);
        }
    }

    same_genre
        .into_iter()
        .chain(same_kind)
        .chain(others)
        .take(12)
        .collect()
}

pub fn render_detail(
    view: &mut BeaverAppView,
    item: &MediaItem,
    window: &mut Window,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    let vh = f32::from(window.viewport_size().height).max(600.0);
    let hero_height = (vh * 0.68).clamp(490.0, 650.0);

    let page_handle = view.scroll_handle_for("page:detail");
    let wheel_handle = page_handle.clone();
    // 垂直滚动纵深视差（与首页一致：0.70x 相对滚动 → 向下补偿 0.30x）
    let scrolled_y = (-f32::from(page_handle.offset().y)).clamp(0.0, hero_height);
    let parallax_y = scrolled_y * 0.30;

    // Google TV 纯锐利全幅剧照（取消高斯模糊，提取动态环境光主色）
    let hero_item = view.detail_data.as_ref().map(|d| &d.item).unwrap_or(item);
    let hero_bg_url = if hero_item.kind == MediaKind::Episode {
        match view.app_settings.episode_backdrop_style {
            EpisodeBackdropStyle::PreferEpisode => hero_item
                .episode_still_url()
                .or(hero_item.backdrop_url.as_deref())
                .or(hero_item.poster_url.as_deref()),
            EpisodeBackdropStyle::PreferSeries => hero_item
                .backdrop_url
                .as_deref()
                .or_else(|| hero_item.episode_still_url())
                .or(hero_item.poster_url.as_deref()),
        }
    } else {
        hero_item
            .backdrop_url
            .as_deref()
            .or(hero_item.poster_url.as_deref())
    };
    let (sharp_backdrop, dynamic_pal) =
        view.services
            .fetch_image(hero_bg_url, &hero_item.server_id, true);
    let shimmer_phase = view.current_shimmer_phase();
    let pal = dynamic_pal.unwrap_or_else(|| fallback_palette_for_title(&item.title));

    // 等待全部片源、音轨字幕、演职员与剧集树就绪后再一次性呈现详情页，避免选项突然跳出
    if view.detail_loading && view.detail_data.is_none() {
        return cinematic_loading_view(pal.ambient_glow_rgba, view.current_spin_phase())
            .into_any_element();
    }

    let detail = view.detail_data.clone();
    let series_tree = view.detail_series_tree.clone();

    let display_item = detail.as_ref().map(|d| &d.item).unwrap_or(item);
    let selected_episode: Option<MediaItem> = series_tree.as_ref().and_then(|tree| {
        let sel_id = view.selected_episode_id.as_deref()?;
        tree.episodes_by_season
            .iter()
            .flat_map(|(_, eps)| eps.iter())
            .find(|ep| ep.id == sel_id)
            .cloned()
    });
    let play_target: MediaItem = selected_episode
        .clone()
        .unwrap_or_else(|| display_item.clone());
    // 片源/音轨/字幕/章节/媒体信息优先展示当前选中集的详情
    let media_detail = view
        .selected_episode_detail
        .clone()
        .or_else(|| detail.clone());

    let (logo_path, _) = if view.app_settings.detail_title_style == DetailTitleStyle::PreferLogo {
        view.services
            .fetch_image(display_item.logo_url.as_deref(), &display_item.server_id, false)
    } else {
        (None, None)
    };
    let play_item = play_target.clone();
    let played_item = display_item.clone();
    let fav_item = display_item.clone();
    let selected_ms_id = media_detail
        .as_ref()
        .and_then(|d| {
            d.media_sources
                .get(view.selected_source_idx)
                .or_else(|| d.media_sources.first())
        })
        .map(|s| s.id.clone());

    let display_genres: Vec<String> = detail
        .as_ref()
        .filter(|d| !d.genres.is_empty())
        .map(|d| d.genres.clone())
        .unwrap_or_else(|| display_item.genres.clone());

    let backdrop_layer = if let Some(path) = sharp_backdrop {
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
        if view.services.is_image_loading(hero_bg_url) {
            ph = ph.child(shimmer_light_overlay(shimmer_phase));
        }
        ph.into_any_element()
    };

    let title_or_logo = if let Some(lp) = logo_path {
        div()
            .max_w(px(400.))
            .h(px(112.))
            .flex()
            .items_end()
            .child(
                img(lp)
                    .max_w(px(400.))
                    .max_h(px(112.))
                    .object_fit(ObjectFit::Contain),
            )
            .into_any_element()
    } else {
        let mut t = div()
            .font_weight(FontWeight::BOLD)
            .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
            .child(display_item.title.clone());
        if display_item.title.chars().count() > 18 {
            t = t.text_3xl();
        } else {
            t = t.text_size(px(40.));
        }
        t.into_any_element()
    };

    let show_original_title = display_item
        .original_title
        .as_ref()
        .filter(|orig| !orig.trim().is_empty() && orig.trim() != display_item.title.trim())
        .cloned();

    let runtime_or_seasons = if display_item.kind == MediaKind::Series {
        series_tree
            .as_ref()
            .filter(|t| !t.seasons.is_empty())
            .map(|t| format!("共 {} 季", t.seasons.len()))
    } else if display_item.duration_sec > 60.0 {
        Some(format!("{} 分钟", (display_item.duration_sec / 60.0).round() as u32))
    } else {
        None
    };

    let genre_inline = display_genres
        .iter()
        .take(3)
        .cloned()
        .collect::<Vec<_>>()
        .join("/");
    let primary_studio = detail
        .as_ref()
        .and_then(|d| d.studios.first().cloned())
        .filter(|s| !s.trim().is_empty());
    let tagline = detail
        .as_ref()
        .and_then(|d| d.tagline.clone())
        .filter(|t| !t.trim().is_empty());

    let resume_ratio = play_target.progress_ratio();
    let has_resume = resume_ratio > 0.02 && !play_target.played;
    let remaining_min = ((play_target.duration_sec - play_target.position_sec).max(0.0) / 60.0)
        .round() as u32;

    let play_label = if let Some(ep) = &selected_episode {
        let code = ep.episode_code();
        if has_resume {
            let pos = BeaverAppView::fmt_sec(ep.position_sec);
            match code {
                Some(c) => format!("继续播放 {c} · {pos}"),
                None => format!("继续播放 {pos}"),
            }
        } else {
            match code {
                Some(c) => format!("播放 {c}"),
                None => "立即播放".to_string(),
            }
        }
    } else if has_resume {
        format!(
            "继续观看 {}",
            BeaverAppView::fmt_sec(play_target.position_sec)
        )
    } else {
        "立即播放".to_string()
    };

    // 提取当前选中的片源、音轨与字幕索引（同时供 Hero 右侧下拉框与下方「媒体信息」已选徽章共用）
    let mut active_src_idx: usize = 0;
    let mut selected_audio_idx_resolved: Option<i32> = None;
    let mut selected_sub_idx_resolved: i32 = -1;

    // 构建 HillsLite 风格片源 / 音频 / 字幕下拉选择区（放在 Hero 渐暗背景上方）
    let media_selector_section = media_detail.as_ref().and_then(|det| {
        if det.media_sources.is_empty() {
            return None;
        }
        active_src_idx = if view.selected_source_idx < det.media_sources.len() {
            view.selected_source_idx
        } else {
            0
        };
        let active_src = &det.media_sources[active_src_idx];

        let version_options: Vec<DetailDropdownOption> = det
            .media_sources
            .iter()
            .enumerate()
            .map(|(idx, src)| {
                let sub = format_source_spec_line(src);
                DetailDropdownOption {
                    value: idx as i32,
                    label: src.name.clone(),
                    subtitle: if sub.is_empty() { None } else { Some(sub) },
                }
            })
            .collect();
        let current_version_label = active_src.name.clone();

        let audio_streams: Vec<&MediaStreamInfo> = active_src
            .streams
            .iter()
            .filter(|s| s.kind.eq_ignore_ascii_case("Audio"))
            .collect();
        let default_audio = audio_streams
            .iter()
            .find(|s| s.is_default)
            .or_else(|| audio_streams.first())
            .copied();
        let current_audio_val = view
            .selected_audio_stream_idx
            .filter(|idx| audio_streams.iter().any(|s| s.index == *idx))
            .or_else(|| default_audio.map(|s| s.index))
            .unwrap_or(-1);
        selected_audio_idx_resolved = (current_audio_val >= 0).then_some(current_audio_val);
        let current_audio_label = audio_streams
            .iter()
            .find(|s| s.index == current_audio_val)
            .map(|s| format_stream_label(s))
            .unwrap_or_else(|| "默认音轨".to_string());
        let audio_options: Vec<DetailDropdownOption> = if audio_streams.is_empty() {
            vec![DetailDropdownOption {
                value: -1,
                label: "默认音轨".to_string(),
                subtitle: None,
            }]
        } else {
            audio_streams
                .iter()
                .map(|s| DetailDropdownOption {
                    value: s.index,
                    label: format_stream_label(s),
                    subtitle: None,
                })
                .collect()
        };

        let sub_streams: Vec<&MediaStreamInfo> = active_src
            .streams
            .iter()
            .filter(|s| s.kind.eq_ignore_ascii_case("Subtitle"))
            .collect();
        let default_sub = sub_streams
            .iter()
            .find(|s| s.is_default)
            .or_else(|| sub_streams.first())
            .copied();
        let current_sub_val = match view.selected_subtitle_stream_idx {
            Some(-1) => -1,
            Some(idx) if sub_streams.iter().any(|s| s.index == idx) => idx,
            _ => default_sub.map(|s| s.index).unwrap_or(-1),
        };
        selected_sub_idx_resolved = current_sub_val;
        let current_sub_label = if current_sub_val == -1 {
            "关闭字幕".to_string()
        } else {
            sub_streams
                .iter()
                .find(|s| s.index == current_sub_val)
                .map(|s| format_stream_label(s))
                .unwrap_or_else(|| "关闭字幕".to_string())
        };
        let mut sub_options: Vec<DetailDropdownOption> = Vec::with_capacity(sub_streams.len() + 1);
        sub_options.push(DetailDropdownOption {
            value: -1,
            label: "关闭字幕".to_string(),
            subtitle: None,
        });
        for s in &sub_streams {
            sub_options.push(DetailDropdownOption {
                value: s.index,
                label: format_stream_label(s),
                subtitle: None,
            });
        }

        let on_version = Rc::new(|this: &mut BeaverAppView, val: i32, cx: &mut Context<BeaverAppView>| {
            let next_idx = val.max(0) as usize;
            if this.selected_source_idx != next_idx {
                this.selected_source_idx = next_idx;
                this.apply_stream_language_prefs();
            }
            cx.notify();
        });
        let on_audio = Rc::new(|this: &mut BeaverAppView, val: i32, cx: &mut Context<BeaverAppView>| {
            this.selected_audio_stream_idx = if val < 0 { None } else { Some(val) };
            cx.notify();
        });
        let on_sub = Rc::new(|this: &mut BeaverAppView, val: i32, cx: &mut Context<BeaverAppView>| {
            this.selected_subtitle_stream_idx = Some(val);
            cx.notify();
        });
        let on_sub2 = Rc::new(|this: &mut BeaverAppView, val: i32, cx: &mut Context<BeaverAppView>| {
            this.selected_secondary_subtitle_stream_idx = if val < 0 { None } else { Some(val) };
            cx.notify();
        });
        let current_sub2_val = match view.selected_secondary_subtitle_stream_idx {
            Some(idx) if sub_streams.iter().any(|s| s.index == idx) => idx,
            _ => -1,
        };
        let current_sub2_label = if current_sub2_val == -1 {
            "关闭次字幕".to_string()
        } else {
            sub_streams
                .iter()
                .find(|s| s.index == current_sub2_val)
                .map(|s| format_stream_label(s))
                .unwrap_or_else(|| "关闭次字幕".to_string())
        };
        let mut sub2_options: Vec<DetailDropdownOption> = Vec::with_capacity(sub_streams.len() + 1);
        sub2_options.push(DetailDropdownOption {
            value: -1,
            label: "关闭次字幕".to_string(),
            subtitle: None,
        });
        for s in &sub_streams {
            sub2_options.push(DetailDropdownOption {
                value: s.index,
                label: format_stream_label(s),
                subtitle: None,
            });
        }

        Some(
            v_flex()
                .flex_shrink_0()
                .w(px(320.))
                .gap_3()
                .child(detail_pill_dropdown(
                    view,
                    "version",
                    "版本:",
                    320.0,
                    420.0,
                    current_version_label,
                    active_src_idx as i32,
                    version_options,
                    34,
                    on_version,
                    cx,
                ))
                .child(detail_pill_dropdown(
                    view,
                    "audio",
                    "音频:",
                    320.0,
                    320.0,
                    current_audio_label,
                    current_audio_val,
                    audio_options,
                    34,
                    on_audio,
                    cx,
                ))
                .child(detail_pill_dropdown(
                    view,
                    "subtitle",
                    "字幕:",
                    320.0,
                    320.0,
                    current_sub_label,
                    current_sub_val,
                    sub_options,
                    34,
                    on_sub,
                    cx,
                ))
                .when(view.app_settings.dual_subtitle, |d| {
                    d.child(detail_pill_dropdown(
                        view,
                        "sub2",
                        "次字幕:",
                        320.0,
                        320.0,
                        current_sub2_label,
                        current_sub2_val,
                        sub2_options,
                        34,
                        on_sub2,
                        cx,
                    ))
                }),
        )
    });

    // 编辑式全幅锐利剧照 Hero（背景容器独立裁剪以防下拉菜单或内容溢出）
    let hero = div()
        .relative()
        .w_full()
        .min_h(px(hero_height))
        .flex()
        .flex_col()
        .justify_end()
        .child(
            div()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .top(px(parallax_y))
                        .left_0()
                        .right_0()
                        .h_full()
                        .child(backdrop_layer),
                )
                // 2) 动态环境光左侧晕染
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .w(relative(0.66))
                        .bg(linear_gradient(
                            90.0,
                            linear_color_stop(rgba(pal.ambient_glow_rgba), 0.0),
                            linear_color_stop(rgba(0x0E0F_1200), 1.0),
                        )),
                )
                // 3) 深炭黑左侧可读性保护渐变
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .w(relative(0.62))
                        .bg(linear_gradient(
                            90.0,
                            linear_color_stop(rgba(0x0E0F_12EB), 0.0),
                            linear_color_stop(rgba(0x0E0F_1200), 1.0),
                        )),
                )
                // 3.5) 右侧轻柔护航渐变（托底右侧版本/音频/字幕下拉框，不遮海报主体）
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .w(relative(0.36))
                        .bg(linear_gradient(
                            270.0,
                            linear_color_stop(rgba(0x0E0F_1288), 0.0),
                            linear_color_stop(rgba(0x0E0F_1200), 1.0),
                        )),
                )
                // 4) 底部平滑融入 #0E0F12 画布
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(relative(0.56))
                        .bg(linear_gradient(
                            180.0,
                            linear_color_stop(rgba(0x0E0F_1200), 0.0),
                            linear_color_stop(rgba(CANVAS_BG_RGBA), 1.0),
                        )),
                ),
        )
        // 左右双栏底对齐前景层：左侧编辑式信息栏 + 右侧片源/音频/字幕下拉选择列
        .child(
            h_flex()
                .relative()
                .w_full()
                .pt(px(116.))
                .px(px(48.))
                .pb(px(36.))
                .items_end()
                .justify_between()
                .gap(px(40.))
                .flex_wrap()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(360.))
                        .max_w(px(640.))
                        .gap_3()
                .child(title_or_logo)
                .when_some(show_original_title, |d, orig| {
                    d.child(
                        div()
                            .text_sm()
                            .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                            .child(orig),
                    )
                })
                // 紧凑 Google TV 元数据条
                .child(
                    h_flex()
                        .gap_3()
                        .items_center()
                        .flex_wrap()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgba(0xE8EA_EDF2))
                        .when_some(display_item.community_rating.filter(|&r| r > 0.0), |d, r| {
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
                            display_item
                                .official_rating
                                .clone()
                                .filter(|s| !s.trim().is_empty()),
                            |d, rating| d.child(rating),
                        )
                        .when_some(display_item.year, |d, y| d.child(y.to_string()))
                        .when_some(runtime_or_seasons, |d, rs| d.child(rs))
                        .when(!genre_inline.is_empty(), |d| d.child(genre_inline))
                        .when_some(display_item.resolution_tag.clone(), |d, tag| {
                            d.child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(6.))
                                    .bg(rgba(0xFFFF_FF1C))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                                    .child(tag),
                            )
                        })
                        .when_some(primary_studio, |d, studio| {
                            d.child(
                                div()
                                    .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                                    .child(studio),
                            )
                        }),
                )
                .when_some(tagline, |d, tl| {
                    d.child(div().text_sm().text_color(rgba(0xCBD5_E1CC)).child(tl))
                })
                .child(
                    div()
                        .max_w(px(620.))
                        .text_sm()
                        .line_clamp(3)
                        .text_color(rgba(0xE8EA_EDDC))
                        .child(if display_item.overview.is_empty() {
                            "暂无简介".to_string()
                        } else {
                            display_item.overview.clone()
                        }),
                )
                // 续播进度条
                .when(has_resume, |d| {
                    d.child(
                        h_flex()
                            .gap_3()
                            .items_center()
                            .pt_1()
                            .child(
                                div()
                                    .w(px(260.))
                                    .h(px(4.))
                                    .rounded_full()
                                    .overflow_hidden()
                                    .bg(rgba(0xFFFF_FF32))
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(resume_ratio))
                                            .rounded_full()
                                            .bg(rgba(GTV_PILL_WHITE_RGBA)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                                    .child(format!(
                                        "已看 {} · 剩余 {} 分钟",
                                        BeaverAppView::fmt_sec(display_item.position_sec),
                                        remaining_min
                                    )),
                            ),
                    )
                })
                // Google TV 主次操作栏
                .child(
                    h_flex()
                        .gap_3()
                        .pt_2()
                        .items_center()
                        .flex_wrap()
                        .child(
                            gtv_primary_pill_btn(
                                "detail-play-btn",
                                IconName::Play,
                                match view.app_settings.external_player.as_str() {
                                    "mpv" => "MPV 播放",
                                    "potplayer" => "PotPlayer 播放",
                                    _ => play_label.as_str(),
                                },
                            )
                            .h(px(44.))
                            .px_6()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.launch_item_playback(
                                    play_item.clone(),
                                    selected_ms_id.clone(),
                                    cx,
                                );
                            })),
                        )
                        .child(
                            gtv_secondary_pill_btn(
                                "detail-fav",
                                if display_item.favorite {
                                    filled_red_heart_icon()
                                } else {
                                    Icon::new(IconName::Heart)
                                },
                                if display_item.favorite {
                                    "已收藏"
                                } else {
                                    "收藏"
                                },
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_favorite(&fav_item, cx);
                            })),
                        )
                        .child(
                            gtv_secondary_pill_btn(
                                "detail-played",
                                IconName::Check,
                                if display_item.played {
                                    "已看"
                                } else {
                                    "标记已看"
                                },
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_played(&played_item, cx);
                            })),
                        ),
                ),
                )
                .when_some(media_selector_section, |d, selector| d.child(selector)),
        );

    // 开放无框式内容区（深炭黑画布直接承载所有横向与网格区块）
    let mut body = v_flex()
        .w_full()
        .min_w_0()
        .pt(px(8.))
        .pb(px(64.))
        .gap_8()
        .bg(rgba(CANVAS_BG_RGBA));

    // 区块 A：剧集选集（若为剧集则置顶展示）
    if let Some(tree) = series_tree
        && !tree.seasons.is_empty()
    {
        let active_season = view
            .selected_season_num
            .unwrap_or(tree.seasons[0].season_number);
        let mut season_tabs = h_flex().px(px(48.)).gap_2().flex_wrap();
        for s in &tree.seasons {
            let snum = s.season_number;
            let actual_cnt = tree
                .episodes_by_season
                .iter()
                .find(|(num, _)| *num == snum)
                .map(|(_, list)| list.len())
                .unwrap_or(0);
            let display_cnt = if actual_cnt > 0 {
                actual_cnt
            } else {
                s.episode_count
            };
            season_tabs = season_tabs.child(
                chip_button(
                    ElementId::Name(format!("season-{snum}").into()),
                    format!("{} ({display_cnt})", s.name),
                    snum == active_season,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected_season_num = Some(snum);
                    cx.notify();
                })),
            );
        }

        let eps = tree
            .episodes_by_season
            .iter()
            .find(|(s, _)| *s == active_season)
            .map(|(_, list)| list.as_slice())
            .unwrap_or(&[]);

        let ep_handle = view.scroll_handle_for("row:detail-episodes");
        let ep_wheel_h = ep_handle.clone();
        let ep_left_h = ep_handle.clone();
        let ep_right_h = ep_handle.clone();
        let ep_cur_x = f32::from(ep_handle.offset().x);
        let ep_max_x = f32::from(ep_handle.max_offset().x).max(0.0);

        let mut ep_inner = h_flex()
            .flex_shrink_0()
            .items_start()
            .px(px(48.))
            .gap(px(16.))
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, cx| {
                match ev.delta {
                    ScrollDelta::Lines(lines) => {
                        if lines.x.abs() > 0.01 {
                            let px_dx = f32::from(ev.delta.pixel_delta(window.line_height()).x);
                            this.smooth_scroll.add_delta(
                                "row:detail-episodes",
                                &ep_wheel_h,
                                ScrollAxis::Horizontal,
                                px_dx * 2.4,
                                11.5,
                            );
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }
                    ScrollDelta::Pixels(_) => {
                        this.smooth_scroll.cancel("row:detail-episodes");
                    }
                }
            }));

        for ep in eps {
            let ep_c = ep.clone();
            let is_selected = view.selected_episode_id.as_deref() == Some(ep.id.as_str());
            let code = ep.episode_code().unwrap_or_else(|| "EP".into());
            let dur_min = (ep.duration_sec / 60.0).round() as u32;
            let progress = ep.progress_ratio();
            let ep_overview = ep.overview.trim().to_string();
            // 每集优先展示该集专属 16:9 剧照（Emby/Jellyfin 的单集 Primary 截图），缺失时再回退整剧剧照
            let ep_img_url = ep
                .episode_still_url()
                .or(ep.backdrop_url.as_deref())
                .or(item.backdrop_url.as_deref());
            let (ep_img, _) = view.services.fetch_image(ep_img_url, &ep.server_id, false);
            let ep_bg = if let Some(path) = ep_img {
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
                if view.services.is_image_loading(ep_img_url) {
                    ph = ph.child(shimmer_light_overlay(shimmer_phase));
                }
                ph.into_any_element()
            };

            let status_text = format!(
                "{dur_min} 分钟{}",
                if ep.played {
                    " · 已看"
                } else if ep.position_sec > 10.0 {
                    " · 观看中"
                } else {
                    ""
                }
            );

            ep_inner = ep_inner.child(
                div()
                    .id(ElementId::Name(format!("ep-{}", ep.id).into()))
                    .w(px(292.))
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
                            .w(px(288.))
                            .h(px(162.))
                            .rounded(px(16.))
                            .overflow_hidden()
                            .bg(rgba(GTV_SURFACE_ALT_RGBA))
                            .border_2()
                            .border_color(if is_selected {
                                rgba(GTV_PILL_WHITE_RGBA)
                            } else {
                                rgba(0xFFFF_FF14)
                            })
                            .hover(|s| {
                                s.border_color(if is_selected {
                                    rgba(GTV_PILL_WHITE_RGBA)
                                } else {
                                    rgba(0xFFFF_FF88)
                                })
                            })
                            .child(ep_bg)
                            .child(
                                div()
                                    .absolute()
                                    .left(px(-2.))
                                    .right(px(-2.))
                                    .bottom(px(-2.))
                                    .h(px(62.))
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
                                    .left(px(10.))
                                    .top(px(10.))
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(6.))
                                    .bg(rgba(0x0E0F_12C4))
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                                    .child(code),
                            )
                            .when(ep.played, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .right(px(10.))
                                        .top(px(10.))
                                        .w(px(22.))
                                        .h(px(22.))
                                        .rounded_full()
                                        .bg(rgba(GTV_PILL_WHITE_RGBA))
                                        .text_color(rgba(GTV_INK_DARK_RGBA))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(IconName::Check),
                                )
                            })
                            .when(progress > 0.02 && !ep.played, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .left(px(10.))
                                        .right(px(10.))
                                        .bottom(px(10.))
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
                                )
                            }),
                    )
                    .child(
                        v_flex()
                            .w_full()
                            .px(px(2.))
                            .gap_0p5()
                            .child(
                                div()
                                    .w_full()
                                    .text_sm()
                                    .font_weight(if is_selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .child(ep.title.clone()),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .text_xs()
                                    .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                                    .child(status_text),
                            )
                            .when(!ep_overview.is_empty(), |d| {
                                d.child(
                                    div()
                                        .w_full()
                                        .pt(px(2.))
                                        .text_xs()
                                        .line_height(px(17.))
                                        .text_color(rgba(0x9AA0_A6D8))
                                        .line_clamp(3)
                                        .child(ep_overview),
                                )
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_detail_episode(ep_c.clone(), cx);
                    })),
            );
        }

        let show_ep_arrows = ep_max_x > 2.0 || eps.len() >= 3;
        let ep_at_left = ep_cur_x >= -1.0;
        let ep_at_right = ep_max_x > 2.0 && ep_cur_x <= -(ep_max_x - 1.0);

        body = body.child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap_3()
                .child(
                    div()
                        .w_full()
                        .px(px(48.))
                        .child(section_header("剧集", Some(format!("共 {} 集", eps.len())))),
                )
                .child(season_tabs)
                .child(
                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .child(
                            div()
                                .id("detail-ep-hscroll")
                                .flex()
                                .flex_row()
                                .items_start()
                                .w_full()
                                .min_w_0()
                                .overflow_x_scroll()
                                .restrict_scroll_to_axis()
                                .track_scroll(&ep_handle)
                                .pt(px(2.))
                                .pb(px(4.))
                                .child(ep_inner),
                        )
                        .when(show_ep_arrows && !ep_at_left, |d| {
                            d.child(
                                floating_circle_btn("ep-left", 34.0)
                                    .absolute()
                                    .left(px(14.))
                                    .top(px(70.))
                                    .child(IconName::ChevronLeft)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.smooth_scroll.add_delta(
                                            "row:detail-episodes",
                                            &ep_left_h,
                                            ScrollAxis::Horizontal,
                                            580.0,
                                            11.5,
                                        );
                                        cx.stop_propagation();
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(show_ep_arrows && !ep_at_right, |d| {
                            d.child(
                                floating_circle_btn("ep-right", 34.0)
                                    .absolute()
                                    .right(px(14.))
                                    .top(px(70.))
                                    .child(IconName::ChevronRight)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.smooth_scroll.add_delta(
                                            "row:detail-episodes",
                                            &ep_right_h,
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

    // 区块 C：Google TV 演职员圆形头像横向行
    if let Some(det) = &detail
        && !det.people.is_empty()
    {
        let cast_handle = view.scroll_handle_for("row:detail-cast");
        let cast_wheel_h = cast_handle.clone();
        let cast_left_h = cast_handle.clone();
        let cast_right_h = cast_handle.clone();
        let cast_cur_x = f32::from(cast_handle.offset().x);
        let cast_max_x = f32::from(cast_handle.max_offset().x).max(0.0);

        let mut cast_inner = h_flex()
            .flex_shrink_0()
            .items_start()
            .px(px(48.))
            .gap(px(18.))
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, cx| {
                match ev.delta {
                    ScrollDelta::Lines(lines) => {
                        if lines.x.abs() > 0.01 {
                            let px_dx = f32::from(ev.delta.pixel_delta(window.line_height()).x);
                            this.smooth_scroll.add_delta(
                                "row:detail-cast",
                                &cast_wheel_h,
                                ScrollAxis::Horizontal,
                                px_dx * 2.2,
                                11.5,
                            );
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }
                    ScrollDelta::Pixels(_) => {
                        this.smooth_scroll.cancel("row:detail-cast");
                    }
                }
            }));

        for (idx, p) in det.people.iter().enumerate() {
            let role = if p.role.trim().is_empty() {
                p.kind.clone()
            } else {
                p.role.clone()
            };

            let is_circle = view.app_settings.cast_avatar_style == CastAvatarStyle::Circle;
            let avatar_path = view.services.fetch_cast_avatar(
                p.avatar_url.as_deref(),
                &item.server_id,
                is_circle,
            );
            let avatar_loading = avatar_path.is_none()
                && view
                    .services
                    .is_avatar_loading(p.avatar_url.as_deref(), is_circle);

            let cast_avatar = match view.app_settings.cast_avatar_style {
                CastAvatarStyle::Circle => {
                    let inner = if let Some(path) = avatar_path {
                        // 头像 PNG 已预处理为 160×160 抗锯齿透明正圆，直接 Contain 完整呈现
                        img(path)
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            .into_any_element()
                    } else {
                        let mut ph = div().relative().size_full().overflow_hidden().child(
                            img(default_avatar_placeholder(true))
                                .size_full()
                                .object_fit(ObjectFit::Contain),
                        );
                        if avatar_loading {
                            ph = ph.child(shimmer_light_overlay(shimmer_phase));
                        }
                        ph.into_any_element()
                    };
                    div()
                        .w(px(68.))
                        .h(px(68.))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(rgba(0x0000_0000))
                        .border_2()
                        .border_color(rgba(0xFFFF_FF1A))
                        .hover(|s| s.border_color(rgba(GTV_PILL_WHITE_RGBA)))
                        .child(inner)
                }
                CastAvatarStyle::RoundedCard => {
                    let inner = if let Some(path) = avatar_path {
                        // 头像 PNG 已预处理为 176×216 抗锯齿透明圆角卡片
                        img(path)
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            .into_any_element()
                    } else {
                        let mut ph = div().relative().size_full().overflow_hidden().child(
                            img(default_avatar_placeholder(false))
                                .size_full()
                                .object_fit(ObjectFit::Contain),
                        );
                        if avatar_loading {
                            ph = ph.child(shimmer_light_overlay(shimmer_phase));
                        }
                        ph.into_any_element()
                    };
                    div()
                        .w(px(88.))
                        .h(px(108.))
                        .rounded(px(14.))
                        .overflow_hidden()
                        .bg(rgba(0x0000_0000))
                        .border_2()
                        .border_color(rgba(0xFFFF_FF1A))
                        .hover(|s| s.border_color(rgba(GTV_PILL_WHITE_RGBA)))
                        .child(inner)
                }
            };
            let p_server_id = item.server_id.clone();
            let p_id = p.id.clone();
            let p_name = p.name.clone();
            cast_inner = cast_inner.child(
                v_flex()
                    .id(ElementId::Name(format!("cast-{idx}").into()))
                    .w(px(104.))
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_person_works(
                            p_server_id.clone(),
                            p_id.clone(),
                            p_name.clone(),
                            cx,
                        );
                    }))
                    .child(cast_avatar)
                    .child(
                        div()
                            .w_full()
                            .text_center()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(p.name.clone()),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_center()
                            .text_xs()
                            .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(role),
                    ),
            );
        }

        let show_cast_arrows = cast_max_x > 2.0;
        let cast_at_left = cast_cur_x >= -1.0;
        let cast_at_right = cast_max_x > 2.0 && cast_cur_x <= -(cast_max_x - 1.0);

        body = body.child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap_3()
                .child(div().w_full().px(px(48.)).child(section_header("演职员", None)))
                .child(
                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .child(
                            div()
                                .id("detail-cast-hscroll")
                                .flex()
                                .flex_row()
                                .items_start()
                                .w_full()
                                .min_w_0()
                                .overflow_x_scroll()
                                .restrict_scroll_to_axis()
                                .track_scroll(&cast_handle)
                                .py(px(2.))
                                .child(cast_inner),
                        )
                        .when(show_cast_arrows && !cast_at_left, |d| {
                            d.child(
                                floating_circle_btn("cast-left", 32.0)
                                    .absolute()
                                    .left(px(14.))
                                    .top(px(20.))
                                    .child(IconName::ChevronLeft)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.smooth_scroll.add_delta(
                                            "row:detail-cast",
                                            &cast_left_h,
                                            ScrollAxis::Horizontal,
                                            440.0,
                                            11.5,
                                        );
                                        cx.stop_propagation();
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(show_cast_arrows && !cast_at_right, |d| {
                            d.child(
                                floating_circle_btn("cast-right", 32.0)
                                    .absolute()
                                    .right(px(14.))
                                    .top(px(20.))
                                    .child(IconName::ChevronRight)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.smooth_scroll.add_delta(
                                            "row:detail-cast",
                                            &cast_right_h,
                                            ScrollAxis::Horizontal,
                                            -440.0,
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

    // 区块 C.1：章节（16:9 横向卡片 + 时间码，点击直接从该章节起播）
    if let Some(det) = &media_detail
        && !det.chapters.is_empty()
    {
        let ch_handle = view.scroll_handle_for("row:detail-chapters");
        let ch_wheel_h = ch_handle.clone();
        let ch_left_h = ch_handle.clone();
        let ch_right_h = ch_handle.clone();
        let ch_cur_x = f32::from(ch_handle.offset().x);
        let ch_max_x = f32::from(ch_handle.max_offset().x).max(0.0);

        let mut ch_inner = h_flex()
            .flex_shrink_0()
            .items_start()
            .px(px(48.))
            .gap(px(16.))
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, cx| {
                match ev.delta {
                    ScrollDelta::Lines(lines) => {
                        if lines.x.abs() > 0.01 {
                            let px_dx = f32::from(ev.delta.pixel_delta(window.line_height()).x);
                            this.smooth_scroll.add_delta(
                                "row:detail-chapters",
                                &ch_wheel_h,
                                ScrollAxis::Horizontal,
                                px_dx * 2.4,
                                11.5,
                            );
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }
                    ScrollDelta::Pixels(_) => {
                        this.smooth_scroll.cancel("row:detail-chapters");
                    }
                }
            }));

        for (idx, ch) in det.chapters.iter().enumerate() {
            let start_sec = ch.start_sec;
            let ch_item = play_target.clone();
            let ch_ms_id = det
                .media_sources
                .get(active_src_idx)
                .map(|s| s.id.clone());
            let (ch_img, _) =
                view.services
                    .fetch_image(ch.image_url.as_deref(), &item.server_id, false);
            let ch_thumb = if let Some(path) = ch_img {
                img(path)
                    .size_full()
                    .rounded(px(14.))
                    .object_fit(ObjectFit::Cover)
                    .into_any_element()
            } else {
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(28.))
                    .text_color(rgba(0x9AA0_A6CC))
                    .child(IconName::BookOpen)
                    .into_any_element()
            };
            ch_inner = ch_inner.child(
                v_flex()
                    .id(ElementId::Name(format!("ch-{idx}").into()))
                    .w(px(224.))
                    .flex_shrink_0()
                    .gap_2()
                    .cursor_pointer()
                    .child(
                        div()
                            .w(px(224.))
                            .h(px(126.))
                            .rounded(px(14.))
                            .overflow_hidden()
                            .bg(rgba(0x1B1F_26FF))
                            .border_2()
                            .border_color(rgba(0xFFFF_FF12))
                            .hover(|s| s.border_color(rgba(GTV_PILL_WHITE_RGBA)))
                            .child(ch_thumb),
                    )
                    .child(
                        v_flex()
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
                                    .child(ch.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                                    .child(fmt_hms(start_sec)),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.launch_item_playback_from(
                            ch_item.clone(),
                            ch_ms_id.clone(),
                            start_sec,
                            cx,
                        );
                    })),
            );
        }

        let show_ch_arrows = ch_max_x > 2.0 || det.chapters.len() >= 5;
        let ch_at_left = ch_cur_x >= -1.0;
        let ch_at_right = ch_max_x > 2.0 && ch_cur_x <= -(ch_max_x - 1.0);

        body = body.child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap_3()
                .child(div().w_full().px(px(48.)).child(section_header("章节", None)))
                .child(
                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .child(
                            div()
                                .id("detail-chapters-hscroll")
                                .flex()
                                .flex_row()
                                .items_start()
                                .w_full()
                                .min_w_0()
                                .overflow_x_scroll()
                                .restrict_scroll_to_axis()
                                .track_scroll(&ch_handle)
                                .py(px(2.))
                                .child(ch_inner),
                        )
                        .when(show_ch_arrows && !ch_at_left, |d| {
                            d.child(
                                floating_circle_btn("ch-left", 32.0)
                                    .absolute()
                                    .left(px(14.))
                                    .top(px(47.))
                                    .child(IconName::ChevronLeft)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.smooth_scroll.add_delta(
                                            "row:detail-chapters",
                                            &ch_left_h,
                                            ScrollAxis::Horizontal,
                                            480.0,
                                            11.5,
                                        );
                                        cx.stop_propagation();
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(show_ch_arrows && !ch_at_right, |d| {
                            d.child(
                                floating_circle_btn("ch-right", 32.0)
                                    .absolute()
                                    .right(px(14.))
                                    .top(px(47.))
                                    .child(IconName::ChevronRight)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.smooth_scroll.add_delta(
                                            "row:detail-chapters",
                                            &ch_right_h,
                                            ScrollAxis::Horizontal,
                                            -480.0,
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

    // 区块 C.2：相册（等高 220px 横向混排 16:9 剧照与 2:3 海报）
    if let Some(det) = &detail
        && !det.gallery_images.is_empty()
    {
        let gal_handle = view.scroll_handle_for("row:detail-gallery");
        let gal_wheel_h = gal_handle.clone();
        let gal_left_h = gal_handle.clone();
        let gal_right_h = gal_handle.clone();
        let gal_cur_x = f32::from(gal_handle.offset().x);
        let gal_max_x = f32::from(gal_handle.max_offset().x).max(0.0);

        let mut gal_inner = h_flex()
            .flex_shrink_0()
            .items_start()
            .px(px(48.))
            .gap(px(16.))
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, cx| {
                match ev.delta {
                    ScrollDelta::Lines(lines) => {
                        if lines.x.abs() > 0.01 {
                            let px_dx = f32::from(ev.delta.pixel_delta(window.line_height()).x);
                            this.smooth_scroll.add_delta(
                                "row:detail-gallery",
                                &gal_wheel_h,
                                ScrollAxis::Horizontal,
                                px_dx * 2.4,
                                11.5,
                            );
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }
                    ScrollDelta::Pixels(_) => {
                        this.smooth_scroll.cancel("row:detail-gallery");
                    }
                }
            }));

        for (idx, g) in det.gallery_images.iter().enumerate() {
            let (card_w, fallback) = if g.is_landscape {
                (390.0_f32, default_backdrop_placeholder())
            } else {
                (147.0_f32, default_poster_placeholder())
            };
            let (img_path, _) =
                view.services
                    .fetch_image(Some(g.url.as_str()), &item.server_id, false);
            let art = if let Some(path) = img_path {
                img(path)
                    .size_full()
                    .rounded(px(12.))
                    .object_fit(ObjectFit::Cover)
                    .into_any_element()
            } else {
                let mut ph = div().relative().size_full().overflow_hidden().child(
                    img(fallback)
                        .size_full()
                        .rounded(px(12.))
                        .object_fit(ObjectFit::Cover),
                );
                if view.services.is_image_loading(Some(g.url.as_str())) {
                    ph = ph.child(shimmer_light_overlay(shimmer_phase));
                }
                ph.into_any_element()
            };
            gal_inner = gal_inner.child(
                div()
                    .id(ElementId::Name(format!("gal-{idx}").into()))
                    .w(px(card_w))
                    .h(px(220.))
                    .flex_shrink_0()
                    .rounded(px(14.))
                    .overflow_hidden()
                    .bg(rgba(0x1619_20FF))
                    .border_2()
                    .border_color(rgba(0xFFFF_FF12))
                    .hover(|s| s.border_color(rgba(GTV_PILL_WHITE_RGBA)))
                    .child(art),
            );
        }

        let show_gal_arrows = gal_max_x > 2.0;
        let gal_at_left = gal_cur_x >= -1.0;
        let gal_at_right = gal_max_x > 2.0 && gal_cur_x <= -(gal_max_x - 1.0);

        body = body.child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap_3()
                .child(div().w_full().px(px(48.)).child(section_header("相册", None)))
                .child(
                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .child(
                            div()
                                .id("detail-gallery-hscroll")
                                .flex()
                                .flex_row()
                                .items_start()
                                .w_full()
                                .min_w_0()
                                .overflow_x_scroll()
                                .restrict_scroll_to_axis()
                                .track_scroll(&gal_handle)
                                .py(px(2.))
                                .child(gal_inner),
                        )
                        .when(show_gal_arrows && !gal_at_left, |d| {
                            d.child(
                                floating_circle_btn("gal-left", 32.0)
                                    .absolute()
                                    .left(px(14.))
                                    .top(px(94.))
                                    .child(IconName::ChevronLeft)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.smooth_scroll.add_delta(
                                            "row:detail-gallery",
                                            &gal_left_h,
                                            ScrollAxis::Horizontal,
                                            520.0,
                                            11.5,
                                        );
                                        cx.stop_propagation();
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(show_gal_arrows && !gal_at_right, |d| {
                            d.child(
                                floating_circle_btn("gal-right", 32.0)
                                    .absolute()
                                    .right(px(14.))
                                    .top(px(94.))
                                    .child(IconName::ChevronRight)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.smooth_scroll.add_delta(
                                            "row:detail-gallery",
                                            &gal_right_h,
                                            ScrollAxis::Horizontal,
                                            -520.0,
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

    // 区块 C.3：外部链接（IMDb / TheMovieDb / Trakt 等胶囊外链按钮）
    if let Some(det) = &detail
        && !det.external_links.is_empty()
    {
        let mut links_row = h_flex().gap_2p5().flex_wrap().items_center();
        for (idx, link) in det.external_links.iter().enumerate() {
            let url = link.url.clone();
            links_row = links_row.child(
                h_flex()
                    .id(ElementId::Name(format!("ext-link-{idx}").into()))
                    .h(px(36.))
                    .px_4()
                    .rounded_full()
                    .bg(rgba(0x1B1E_26D8))
                    .border_1()
                    .border_color(rgba(0xFFFF_FF20))
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(0x282C_36EC)).border_color(rgba(0xFFFF_FF55)))
                    .child(
                        div()
                            .text_color(rgba(0xE8EA_EDCC))
                            .child(IconName::ExternalLink),
                    )
                    .child(link.name.clone())
                    .on_click(move |_, _, cx| {
                        cx.open_url(&url);
                    }),
            );
        }
        body = body.child(
            v_flex()
                .w_full()
                .min_w_0()
                .px(px(48.))
                .gap_3()
                .child(section_header("外部链接", None))
                .child(links_row),
        );
    }

    // 区块 C.4：媒体信息（当前片源摘要 + 横向音视频字幕流详细参数卡片）
    if let Some(det) = &media_detail
        && let Some(active_src) = det
            .media_sources
            .get(active_src_idx)
            .or_else(|| det.media_sources.first())
    {
        let mut summary_parts: Vec<String> = Vec::new();
        if !active_src.container.trim().is_empty() {
            summary_parts.push(active_src.container.trim().to_uppercase());
        }
        if let Some(bytes) = active_src.size_bytes {
            summary_parts.push(format_size_bytes(bytes));
        }
        if play_target.duration_sec > 1.0 {
            summary_parts.push(fmt_duration_cn(play_target.duration_sec));
        }
        if let Some(date) = det.date_created.as_deref().filter(|s| !s.trim().is_empty()) {
            summary_parts.push(date.trim().to_string());
        }

        let mi_handle = view.scroll_handle_for("row:detail-media-info");
        let mi_wheel_h = mi_handle.clone();
        let mi_left_h = mi_handle.clone();
        let mi_right_h = mi_handle.clone();
        let mi_cur_x = f32::from(mi_handle.offset().x);
        let mi_max_x = f32::from(mi_handle.max_offset().x).max(0.0);

        let mut mi_inner = h_flex()
            .flex_shrink_0()
            .items_stretch()
            .px(px(48.))
            .gap(px(14.))
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, cx| {
                match ev.delta {
                    ScrollDelta::Lines(lines) => {
                        if lines.x.abs() > 0.01 {
                            let px_dx = f32::from(ev.delta.pixel_delta(window.line_height()).x);
                            this.smooth_scroll.add_delta(
                                "row:detail-media-info",
                                &mi_wheel_h,
                                ScrollAxis::Horizontal,
                                px_dx * 2.4,
                                11.5,
                            );
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }
                    ScrollDelta::Pixels(_) => {
                        this.smooth_scroll.cancel("row:detail-media-info");
                    }
                }
            }));

        for (idx, st) in active_src.streams.iter().enumerate() {
            let (icon, kind_cn, is_selected) = if st.kind.eq_ignore_ascii_case("Video") {
                (IconName::Film, "视频", true)
            } else if st.kind.eq_ignore_ascii_case("Audio") {
                (
                    IconName::AudioLines,
                    "音频",
                    selected_audio_idx_resolved == Some(st.index),
                )
            } else if st.kind.eq_ignore_ascii_case("Subtitle") {
                (
                    IconName::Captions,
                    "字幕",
                    selected_sub_idx_resolved == st.index,
                )
            } else {
                (IconName::Captions, st.kind.as_str(), false)
            };

            let mut card = v_flex()
                .id(ElementId::Name(format!("mi-stream-{idx}").into()))
                .w(px(276.))
                .flex_shrink_0()
                .p_4()
                .gap_1()
                .rounded(px(16.))
                .bg(rgba(0x1619_20D8))
                .border_1()
                .border_color(rgba(0xFFFF_FF1A))
                .child(
                    h_flex()
                        .w_full()
                        .pb_2()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            h_flex()
                                .gap_1p5()
                                .items_center()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                                .child(icon)
                                .child(kind_cn.to_string()),
                        )
                        .when(is_selected, |d| {
                            d.child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(rgba(0xFFFF_FF18))
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                                    .child(IconName::Check)
                                    .child("已选"),
                            )
                        }),
                )
                .child(media_kv_row("类型", st.kind.clone()))
                .child(media_kv_row("索引", st.index.to_string()));

            if !st.display_title.trim().is_empty() {
                card = card.child(media_kv_row("显示标题", st.display_title.trim().to_string()));
            }
            if let Some(title) = st.title.as_deref().filter(|s| !s.trim().is_empty()) {
                card = card.child(media_kv_row("标题", title.trim().to_string()));
            }
            if let Some(dl) = st
                .display_language
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                card = card.child(media_kv_row("显示语言", dl.trim().to_string()));
            }
            if let Some(lang) = st.language.as_deref().filter(|s| !s.trim().is_empty()) {
                card = card.child(media_kv_row("语言", lang.trim().to_string()));
            }
            if !st.codec.trim().is_empty() {
                card = card.child(media_kv_row("编码器", st.codec.trim().to_string()));
            }
            if let Some(bps) = st.bitrate.filter(|&v| v > 0) {
                card = card.child(media_kv_row("码率", fmt_stream_bitrate(bps)));
            }
            if let Some(vr) = st.video_range.as_deref().filter(|s| !s.trim().is_empty()) {
                card = card.child(media_kv_row("动态范围", vr.trim().to_string()));
            }
            if let Some(bd) = st.bit_depth.filter(|&v| v > 0) {
                card = card.child(media_kv_row("位深度", bd.to_string()));
            }
            if let Some(pf) = st.pixel_format.as_deref().filter(|s| !s.trim().is_empty()) {
                card = card.child(media_kv_row("像素格式", pf.trim().to_string()));
            }
            if let Some(w) = st.width.filter(|&v| v > 0) {
                card = card.child(media_kv_row("宽度", w.to_string()));
            }
            if let Some(h) = st.height.filter(|&v| v > 0) {
                card = card.child(media_kv_row("高度", h.to_string()));
            }
            if let Some(ar) = st.aspect_ratio.as_deref().filter(|s| !s.trim().is_empty()) {
                card = card.child(media_kv_row("长宽比", ar.trim().to_string()));
            }
            if let Some(fps) = st.frame_rate.filter(|&v| v > 0.0) {
                card = card.child(media_kv_row("帧率", fmt_frame_rate(fps)));
            }
            if let Some(ch) = st.channels.filter(|&v| v > 0) {
                card = card.child(media_kv_row("声道", ch.to_string()));
            }
            if let Some(sr) = st.sample_rate.filter(|&v| v > 0) {
                card = card.child(media_kv_row("采样率", sr.to_string()));
            }
            card = card
                .child(media_kv_row(
                    "默认",
                    if st.is_default { "true" } else { "false" }.to_string(),
                ))
                .child(media_kv_row(
                    "外部",
                    if st.is_external { "true" } else { "false" }.to_string(),
                ));

            mi_inner = mi_inner.child(card);
        }

        let show_mi_arrows = mi_max_x > 2.0;
        let mi_at_left = mi_cur_x >= -1.0;
        let mi_at_right = mi_max_x > 2.0 && mi_cur_x <= -(mi_max_x - 1.0);

        body = body.child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap_3()
                .child(div().w_full().px(px(48.)).child(section_header("媒体信息", None)))
                .child(
                    v_flex()
                        .px(px(48.))
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(0xE8EA_EDCC))
                                .child(active_src.name.clone()),
                        )
                        .when(!summary_parts.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_xs()
                                    .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                                    .child(summary_parts.join(" · ")),
                            )
                        }),
                )
                .when(!active_src.streams.is_empty(), |d| {
                    d.child(
                        div()
                            .relative()
                            .w_full()
                            .min_w_0()
                            .child(
                                div()
                                    .id("detail-media-info-hscroll")
                                    .flex()
                                    .flex_row()
                                    .items_stretch()
                                    .w_full()
                                    .min_w_0()
                                    .overflow_x_scroll()
                                    .restrict_scroll_to_axis()
                                    .track_scroll(&mi_handle)
                                    .py(px(2.))
                                    .child(mi_inner),
                            )
                            .when(show_mi_arrows && !mi_at_left, |d| {
                                d.child(
                                    floating_circle_btn("mi-left", 32.0)
                                        .absolute()
                                        .left(px(14.))
                                        .top(px(120.))
                                        .child(IconName::ChevronLeft)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.smooth_scroll.add_delta(
                                                "row:detail-media-info",
                                                &mi_left_h,
                                                ScrollAxis::Horizontal,
                                                520.0,
                                                11.5,
                                            );
                                            cx.stop_propagation();
                                            cx.notify();
                                        })),
                                )
                            })
                            .when(show_mi_arrows && !mi_at_right, |d| {
                                d.child(
                                    floating_circle_btn("mi-right", 32.0)
                                        .absolute()
                                        .right(px(14.))
                                        .top(px(120.))
                                        .child(IconName::ChevronRight)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.smooth_scroll.add_delta(
                                                "row:detail-media-info",
                                                &mi_right_h,
                                                ScrollAxis::Horizontal,
                                                -520.0,
                                                11.5,
                                            );
                                            cx.stop_propagation();
                                            cx.notify();
                                        })),
                                )
                            }),
                    )
                }),
        );
    }

    // 区块 D：更多推荐（2:3 圆角海报横向行）
    let related = collect_related_items(view, display_item, &display_genres);
    if !related.is_empty() {
        let rel_handle = view.scroll_handle_for("row:detail-related");
        let rel_wheel_h = rel_handle.clone();
        let rel_left_h = rel_handle.clone();
        let rel_right_h = rel_handle.clone();
        let rel_cur_x = f32::from(rel_handle.offset().x);
        let rel_max_x = f32::from(rel_handle.max_offset().x).max(0.0);

        let mut rel_inner = h_flex()
            .flex_shrink_0()
            .items_start()
            .px(px(48.))
            .gap(px(16.))
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, cx| {
                match ev.delta {
                    ScrollDelta::Lines(lines) => {
                        if lines.x.abs() > 0.01 {
                            let px_dx = f32::from(ev.delta.pixel_delta(window.line_height()).x);
                            this.smooth_scroll.add_delta(
                                "row:detail-related",
                                &rel_wheel_h,
                                ScrollAxis::Horizontal,
                                px_dx * 2.4,
                                11.5,
                            );
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }
                    ScrollDelta::Pixels(_) => {
                        this.smooth_scroll.cancel("row:detail-related");
                    }
                }
            }));

        for rel in &related {
            let rel_c = rel.clone();
            let (poster_path, _) = view.services.fetch_image(
                rel.poster_url.as_deref(),
                &rel.server_id,
                false,
            );
            let card_shimmer = if poster_path.is_none()
                && view.services.is_image_loading(rel.poster_url.as_deref())
            {
                Some(shimmer_phase)
            } else {
                None
            };
            rel_inner = rel_inner.child(
                poster_card(
                    ElementId::Name(format!("rel-{}", rel.id).into()),
                    rel,
                    poster_path,
                    card_shimmer,
                    164.0,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_detail(rel_c.clone(), cx);
                })),
            );
        }

        let show_rel_arrows = rel_max_x > 2.0 || related.len() >= 5;
        let rel_at_left = rel_cur_x >= -1.0;
        let rel_at_right = rel_max_x > 2.0 && rel_cur_x <= -(rel_max_x - 1.0);

        body = body.child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap_3()
                .child(div().w_full().px(px(48.)).child(section_header("更多推荐", None)))
                .child(
                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .child(
                            div()
                                .id("detail-related-hscroll")
                                .flex()
                                .flex_row()
                                .items_start()
                                .w_full()
                                .min_w_0()
                                .overflow_x_scroll()
                                .restrict_scroll_to_axis()
                                .track_scroll(&rel_handle)
                                .pt(px(2.))
                                .pb(px(4.))
                                .child(rel_inner),
                        )
                        .when(show_rel_arrows && !rel_at_left, |d| {
                            d.child(
                                floating_circle_btn("rel-left", 34.0)
                                    .absolute()
                                    .left(px(14.))
                                    .top(px(108.))
                                    .child(IconName::ChevronLeft)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.smooth_scroll.add_delta(
                                            "row:detail-related",
                                            &rel_left_h,
                                            ScrollAxis::Horizontal,
                                            560.0,
                                            11.5,
                                        );
                                        cx.stop_propagation();
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(show_rel_arrows && !rel_at_right, |d| {
                            d.child(
                                floating_circle_btn("rel-right", 34.0)
                                    .absolute()
                                    .right(px(14.))
                                    .top(px(108.))
                                    .child(IconName::ChevronRight)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.smooth_scroll.add_delta(
                                            "row:detail-related",
                                            &rel_right_h,
                                            ScrollAxis::Horizontal,
                                            -560.0,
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

    div()
        .relative()
        .size_full()
        .child(
            v_flex()
                .id("detail-page-scroll")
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
                                            "page:detail",
                                            &wheel_handle,
                                            ScrollAxis::Vertical,
                                            px_dy * 1.9,
                                            13.0,
                                        );
                                        cx.stop_propagation();
                                        cx.notify();
                                    }
                                }
                                ScrollDelta::Pixels(_) => {
                                    this.smooth_scroll.cancel("page:detail");
                                    cx.notify();
                                }
                            }
                        }))
                        .child(hero)
                        .child(body),
                ),
        )
        .child(
            Scrollbar::vertical(&page_handle)
                .id("sb-detail-page")
                .mode(ScrollbarMode::Hover),
        )
        .into_any_element()
}
