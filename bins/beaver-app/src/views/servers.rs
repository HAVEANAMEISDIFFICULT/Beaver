use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use beaver_core::{
    Anime4kPreset, CastAvatarStyle, DetailTitleStyle, EpisodeBackdropStyle, HdrMode,
    PlaybackQuality, ProxyMode, RequestIdentity, SeriesClickAction, SkipMarkerMode, SubAssOverride,
    VideoBackend, VideoOutputDriver, mpv_logs_dir,
};
use beaver_storage::{
    SyncProviderKind, default_data_cache_dir, default_db_path, default_image_cache_dir,
};
use beaver_ui_kit::{
    CANVAS_BG_RGBA, GTV_INK_DARK_RGBA, GTV_PILL_WHITE_RGBA, GTV_TEXT_PRIMARY_RGBA,
    GTV_TEXT_SECONDARY_RGBA, gtv_primary_pill_btn, gtv_secondary_pill_btn,
};
use beaver_win32::detect_windows_system_proxy;
use crate::external_player::{detect_mpv_exe, detect_potplayer_exe};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    h_flex,
    input::Input,
    scroll::{Scrollbar, ScrollbarMode},
    slider::{Slider, SliderState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::app_ui::BeaverAppView;
use crate::motion::ScrollAxis;
use crate::state::SettingsTab;

/// 分组设置卡片底色（对照参考图深炭青黑）
const SETTINGS_CARD_BG_RGBA: u32 = 0x1316_1CFF;
/// 导航栏选中态柔和磨砂胶囊底色
const SETTINGS_NAV_ACTIVE_RGBA: u32 = 0x282C_34E6;
/// 下拉选择器药丸底色
const SETTINGS_SELECT_BG_RGBA: u32 = 0x1B1E_26FF;

pub fn render_servers(
    view: &mut BeaverAppView,
    _window: &mut Window,
    cx: &mut Context<BeaverAppView>,
) -> impl IntoElement {
    let active_tab = view.settings_tab;
    let nav_handle = view.scroll_handle_for("page:settings-nav");
    let page_handle = view.scroll_handle_for("page:servers");
    let wheel_handle = page_handle.clone();

    // ── 左侧分组导航栏（通用 / 播放器 / 关于） ─────────────────────────────
    let mut nav_inner = v_flex().w_full().gap_1().pb(px(32.));

    nav_inner = nav_inner.child(nav_group_title("通用"));
    for &tab in SettingsTab::GENERAL_GROUP {
        let active = active_tab == tab;
        nav_inner = nav_inner.child(nav_item_btn(tab, active).on_click(cx.listener(
            move |this, _, _, cx| {
                this.settings_tab = tab;
                this.open_setting_dropdown = None;
                this.expanded_setting_disclosure = None;
                this.smooth_scroll.cancel("page:servers");
                this.scroll_handle_for("page:servers")
                    .set_offset(point(px(0.), px(0.)));
                if matches!(tab, SettingsTab::Library | SettingsTab::PlayerCache) {
                    this.refresh_cache_stats();
                }
                cx.notify();
            },
        )));
    }

    nav_inner = nav_inner.child(nav_group_title("播放器"));
    for &tab in SettingsTab::PLAYER_GROUP {
        let active = active_tab == tab;
        nav_inner = nav_inner.child(nav_item_btn(tab, active).on_click(cx.listener(
            move |this, _, _, cx| {
                this.settings_tab = tab;
                this.open_setting_dropdown = None;
                this.expanded_setting_disclosure = None;
                this.smooth_scroll.cancel("page:servers");
                this.scroll_handle_for("page:servers")
                    .set_offset(point(px(0.), px(0.)));
                if matches!(tab, SettingsTab::Library | SettingsTab::PlayerCache) {
                    this.refresh_cache_stats();
                }
                cx.notify();
            },
        )));
    }

    nav_inner = nav_inner.child(nav_group_title("关于"));
    for &tab in SettingsTab::ABOUT_GROUP {
        let active = active_tab == tab;
        nav_inner = nav_inner.child(nav_item_btn(tab, active).on_click(cx.listener(
            move |this, _, _, cx| {
                this.settings_tab = tab;
                this.open_setting_dropdown = None;
                this.expanded_setting_disclosure = None;
                this.smooth_scroll.cancel("page:servers");
                this.scroll_handle_for("page:servers")
                    .set_offset(point(px(0.), px(0.)));
                cx.notify();
            },
        )));
    }

    let sidebar = div()
        .id("settings-sidebar-scroll")
        .w(px(236.))
        .h_full()
        .flex_shrink_0()
        .overflow_y_scroll()
        .restrict_scroll_to_axis()
        .track_scroll(&nav_handle)
        .px(px(16.))
        .pt(px(4.))
        .child(nav_inner);

    // ── 右侧设置主体内容 ───────────────────────────────────────────────────
    let (section_title, section_body) = match active_tab {
        SettingsTab::General => ("常规", render_general_tab(view, cx)),
        SettingsTab::Library => ("媒体库", render_library_tab(view, cx)),
        SettingsTab::Backup => ("备份与还原", render_backup_tab(view, cx)),
        SettingsTab::Sync => ("同步", render_sync_tab(view, cx)),
        SettingsTab::Network => ("网络", render_network_tab(view, cx)),
        SettingsTab::PlayerInteraction => ("默认与交互", render_player_interaction_tab(view, cx)),
        SettingsTab::PlayerConfig => ("播放配置", render_player_config_tab(view, cx)),
        SettingsTab::PlayerCache => ("播放缓存", render_player_cache_tab(view, cx)),
        SettingsTab::SubtitleStyle => ("字幕样式", render_subtitle_style_tab(view, cx)),
        SettingsTab::OnlineSubtitles => ("在线字幕源", render_online_subtitles_tab(view, cx)),
        SettingsTab::ExternalPlayer => ("外部播放器", render_external_player_tab(view, cx)),
        SettingsTab::Danmaku => ("弹幕", render_danmaku_tab(view, cx)),
        SettingsTab::About => ("Beaver", render_about_tab(view, cx)),
    };

    let content_panel = div()
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .child(
            v_flex()
                .id("servers-scroll")
                .size_full()
                .min_w_0()
                .overflow_y_scroll()
                .overflow_x_hidden()
                .restrict_scroll_to_axis()
                .track_scroll(&page_handle)
                .child(
                    v_flex()
                        .w_full()
                        .max_w(px(1100.))
                        .min_w_0()
                        .flex_shrink_0()
                        .px(px(36.))
                        .pt(px(10.))
                        .pb(px(56.))
                        .gap_5()
                        .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, cx| {
                            match ev.delta {
                                ScrollDelta::Lines(lines) => {
                                    if lines.y.abs() > 0.001 {
                                        let px_dy =
                                            f32::from(ev.delta.pixel_delta(window.line_height()).y);
                                        this.smooth_scroll.add_delta(
                                            "page:servers",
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
                                    this.smooth_scroll.cancel("page:servers");
                                    cx.notify();
                                }
                            }
                        }))
                        .child(
                            div()
                                .text_2xl()
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                                .child(section_title),
                        )
                        .child(section_body),
                ),
        )
        .child(
            Scrollbar::vertical(&page_handle)
                .id("sb-servers-page")
                .mode(ScrollbarMode::Hover),
        );

    h_flex()
        .size_full()
        .min_w_0()
        .bg(rgba(CANVAS_BG_RGBA))
        .pt(px(72.))
        .child(sidebar)
        .child(content_panel)
}

// ─────────────────────────────────────────────────────────────────────────────
// 左侧导航与右侧设置卡片原语（严格 1:1 复刻设计图）
// ─────────────────────────────────────────────────────────────────────────────

fn nav_group_title(label: &'static str) -> Div {
    div()
        .px_3p5()
        .pt(px(16.))
        .pb(px(6.))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgba(0x9AA0_A6CC))
        .child(label)
}

fn nav_item_btn(tab: SettingsTab, active: bool) -> Stateful<Div> {
    let base = div()
        .id(ElementId::Name(format!("stab-{tab:?}").into()))
        .w_full()
        .h(px(40.))
        .px_4()
        .rounded_full()
        .flex()
        .items_center()
        .text_sm()
        .cursor_pointer()
        .border_1()
        .child(tab.display_name());

    if active {
        base.bg(rgba(SETTINGS_NAV_ACTIVE_RGBA))
            .border_color(rgba(0xFFFF_FF2E))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
    } else {
        base.bg(rgba(0x0000_0000))
            .border_color(rgba(0x0000_0000))
            .font_weight(FontWeight::NORMAL)
            .text_color(rgba(0xE8EA_EDCC))
            .hover(|s| s.bg(rgba(0xFFFF_FF0E)).text_color(rgba(GTV_TEXT_PRIMARY_RGBA)))
    }
}

/// 分组圆角卡片容器，自动在相邻行之间插入 1px 细分割线
fn settings_group_card(rows: Vec<AnyElement>) -> Div {
    let mut card = v_flex()
        .w_full()
        .rounded(px(16.))
        .bg(rgba(SETTINGS_CARD_BG_RGBA))
        .border_1()
        .border_color(rgba(0xFFFF_FF12));

    let total = rows.len();
    for (idx, row) in rows.into_iter().enumerate() {
        card = card.child(row);
        if idx + 1 < total {
            card = card.child(div().w_full().h(px(1.)).bg(rgba(0xFFFF_FF0E)));
        }
    }
    card
}

/// 左侧标题 + 副标题说明块（副标题为空时仅渲染标题并自动垂直居中）
fn row_text_block(title: &'static str, desc: impl Into<SharedString>) -> Div {
    let desc: SharedString = desc.into();
    let mut block = v_flex()
        .flex_1()
        .min_w_0()
        .gap_0p5()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                .child(title),
        );
    if !desc.is_empty() {
        block = block.child(
            div()
                .text_xs()
                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                .child(desc),
        );
    }
    block
}

/// 在两个 `0xRRGGBBAA` 颜色之间进行线性插值，驱动开关拨片过渡色
fn lerp_rgba(from: u32, to: u32, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    let mix = |shift: u32| -> u32 {
        let a = ((from >> shift) & 0xFF) as f32;
        let b = ((to >> shift) & 0xFF) as f32;
        (a + (b - a) * t).round().clamp(0.0, 255.0) as u32
    };
    rgba((mix(24) << 24) | (mix(16) << 16) | (mix(8) << 8) | mix(0))
}

/// 高对比反色开关拨片（支持连续插值滑动、轻微弹性拉伸与底色渐变）
fn toggle_switch_pill(progress: f32) -> Div {
    let p = progress.clamp(0.0, 1.0);
    let thumb_h = 16.0 + 2.0 * p;
    let stretch = (p * std::f32::consts::PI).sin() * 3.5;
    let thumb_w = thumb_h + stretch;
    let left = (4.0 + 19.0 * p - stretch * 0.5).clamp(3.0, 41.0 - thumb_w);
    let top = (24.0 - thumb_h) * 0.5;

    div()
        .relative()
        .w(px(46.))
        .h(px(26.))
        .rounded_full()
        .border_1()
        .border_color(lerp_rgba(0xFFFF_FF22, GTV_PILL_WHITE_RGBA, p))
        .bg(lerp_rgba(0x2C30_38FF, GTV_PILL_WHITE_RGBA, p))
        .flex_shrink_0()
        .child(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(thumb_w))
                .h(px(thumb_h))
                .rounded_full()
                .bg(lerp_rgba(GTV_PILL_WHITE_RGBA, GTV_INK_DARK_RGBA, p)),
        )
}

/// 开关设置行（整行可点击切换，带拨片滑动/变色动画）
fn settings_toggle_row(
    view: &BeaverAppView,
    id: &'static str,
    title: &'static str,
    desc: impl Into<SharedString>,
    checked: bool,
    on_toggle: impl Fn(&mut BeaverAppView, &mut Context<BeaverAppView>) + 'static,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    let progress = view.switch_motion.value(id, checked, Instant::now());
    h_flex()
        .id(id)
        .w_full()
        .px(px(24.))
        .py(px(18.))
        .gap_6()
        .items_center()
        .justify_between()
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0xFFFF_FF06)))
        .child(row_text_block(title, desc))
        .child(toggle_switch_pill(progress))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.open_setting_dropdown = None;
            this.switch_motion.animate(id, checked, !checked, Instant::now());
            on_toggle(this, cx);
        }))
        .into_any_element()
}

/// 动态字符串选项的圆角药丸下拉选择器行（供本机 GPU 列表等运行时动态项使用）
#[allow(clippy::too_many_arguments)]
fn settings_select_row_dynamic(
    key: &'static str,
    title: &'static str,
    desc: impl Into<SharedString>,
    current_label: String,
    options: Vec<(String, String)>,
    current_val: String,
    view: &BeaverAppView,
    on_select: impl Fn(&mut BeaverAppView, String, &mut Context<BeaverAppView>) + 'static + Clone,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    let is_open = view.open_setting_dropdown == Some(key);

    let trigger = h_flex()
        .id(ElementId::Name(format!("sel-trg-{key}").into()))
        .min_w(px(188.))
        .max_w(px(320.))
        .h(px(38.))
        .px_4()
        .rounded_full()
        .bg(rgba(SETTINGS_SELECT_BG_RGBA))
        .border_1()
        .border_color(if is_open {
            rgba(0xF1F3_F499)
        } else {
            rgba(0xFFFF_FF20)
        })
        .items_center()
        .justify_between()
        .gap_3()
        .flex_shrink_0()
        .cursor_pointer()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
        .hover(|s| s.bg(rgba(0x2529_34FF)).border_color(rgba(0xFFFF_FF44)))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(current_label),
        )
        .child(if is_open {
            IconName::ChevronUp
        } else {
            IconName::ChevronDown
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let just_closed = matches!(
                    this.setting_dropdown_closed_at,
                    Some((closed_key, ts))
                        if closed_key == key && ts.elapsed() < Duration::from_millis(80)
                );
                if this.open_setting_dropdown == Some(key) {
                    this.open_setting_dropdown = None;
                    this.setting_dropdown_closed_at = None;
                    this.dropdown_motion.clear(&format!("setting:{key}"));
                } else if just_closed {
                    this.setting_dropdown_closed_at = None;
                } else {
                    this.open_setting_dropdown = Some(key);
                    this.setting_dropdown_closed_at = None;
                    this.dropdown_motion
                        .trigger(format!("setting:{key}"), Instant::now());
                }
                cx.notify();
            }),
        );

    let mut trigger_wrap = div().relative().flex_shrink_0().child(trigger);

    if is_open {
        let est_h = (options.len() as f32 * 38.0 + 20.0).clamp(64.0, 360.0);
        let anim = view
            .dropdown_motion
            .sample(&format!("setting:{key}"), Instant::now());
        let offset_y = anim.map(|(p, _)| 6.0 - 10.0 * (1.0 - p)).unwrap_or(6.0);

        let mut menu_list = v_flex()
            .id(ElementId::Name(format!("sel-menu-list-{key}").into()))
            .w_full()
            .gap_1()
            .max_h(px(300.))
            .overflow_y_scroll();

        for (idx, (val, label)) in options.into_iter().enumerate() {
            let selected = val == current_val;
            let on_sel = on_select.clone();
            let mut item = h_flex()
                .id(ElementId::Name(format!("sel-{key}-{idx}").into()))
                .w_full()
                .px_3p5()
                .py_2()
                .rounded_xl()
                .items_center()
                .justify_between()
                .gap_2()
                .text_xs()
                .cursor_pointer()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(label),
                );

            if selected {
                item = item
                    .bg(rgba(GTV_PILL_WHITE_RGBA))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgba(GTV_INK_DARK_RGBA))
                    .child(IconName::Check);
            } else {
                item = item
                    .bg(rgba(0x0000_0000))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                    .hover(|s| s.bg(rgba(0xFFFF_FF14)));
            }

            item = item.on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.open_setting_dropdown = None;
                this.dropdown_motion.clear(&format!("setting:{key}"));
                on_sel(this, val.clone(), cx);
            }));
            menu_list = menu_list.child(item);
        }

        let mut menu = v_flex()
            .id(ElementId::Name(format!("sel-menu-{key}").into()))
            .w(px(300.))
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
                if this.open_setting_dropdown == Some(key) {
                    this.open_setting_dropdown = None;
                    this.setting_dropdown_closed_at = Some((key, Instant::now()));
                    this.dropdown_motion.clear(&format!("setting:{key}"));
                    cx.notify();
                }
            }))
            .on_scroll(|_, _, cx| cx.stop_propagation())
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
                .with_priority(10),
            ),
        );
    }

    h_flex()
        .w_full()
        .px(px(24.))
        .py(px(18.))
        .gap_6()
        .items_center()
        .justify_between()
        .child(row_text_block(title, desc))
        .child(trigger_wrap)
        .into_any_element()
}

/// 圆角药丸下拉选择器行（点击原位展开选项面板）
fn settings_select_row<T: Copy + PartialEq + 'static>(
    key: &'static str,
    title: &'static str,
    desc: impl Into<SharedString>,
    current_label: &'static str,
    options: &'static [(T, &'static str)],
    current_val: T,
    view: &BeaverAppView,
    on_select: impl Fn(&mut BeaverAppView, T, &mut Context<BeaverAppView>) + 'static + Clone,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    let is_open = view.open_setting_dropdown == Some(key);

    let trigger = h_flex()
        .id(ElementId::Name(format!("sel-trg-{key}").into()))
        .min_w(px(188.))
        .h(px(38.))
        .px_4()
        .rounded_full()
        .bg(rgba(SETTINGS_SELECT_BG_RGBA))
        .border_1()
        .border_color(if is_open {
            rgba(0xF1F3_F499)
        } else {
            rgba(0xFFFF_FF20)
        })
        .items_center()
        .justify_between()
        .gap_3()
        .flex_shrink_0()
        .cursor_pointer()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
        .hover(|s| s.bg(rgba(0x2529_34FF)).border_color(rgba(0xFFFF_FF44)))
        .child(current_label)
        .child(if is_open {
            IconName::ChevronUp
        } else {
            IconName::ChevronDown
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let just_closed = matches!(
                    this.setting_dropdown_closed_at,
                    Some((closed_key, ts))
                        if closed_key == key && ts.elapsed() < Duration::from_millis(80)
                );
                if this.open_setting_dropdown == Some(key) {
                    this.open_setting_dropdown = None;
                    this.setting_dropdown_closed_at = None;
                    this.dropdown_motion.clear(&format!("setting:{key}"));
                } else if just_closed {
                    // 同一次按下已由 on_mouse_down_out 收起，防止再次展开
                    this.setting_dropdown_closed_at = None;
                } else {
                    this.open_setting_dropdown = Some(key);
                    this.setting_dropdown_closed_at = None;
                    this.dropdown_motion
                        .trigger(format!("setting:{key}"), Instant::now());
                }
                cx.notify();
            }),
        );

    let mut trigger_wrap = div().relative().flex_shrink_0().child(trigger);

    if is_open {
        let est_h = (options.len() as f32 * 38.0 + 20.0).clamp(64.0, 360.0);
        let anim = view
            .dropdown_motion
            .sample(&format!("setting:{key}"), Instant::now());
        let offset_y = anim.map(|(p, _)| 6.0 - 10.0 * (1.0 - p)).unwrap_or(6.0);

        let mut menu = v_flex()
            .id(ElementId::Name(format!("sel-menu-{key}").into()))
            .w(px(220.))
            .p_1p5()
            .gap_1()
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
                if this.open_setting_dropdown == Some(key) {
                    this.open_setting_dropdown = None;
                    this.setting_dropdown_closed_at = Some((key, Instant::now()));
                    this.dropdown_motion.clear(&format!("setting:{key}"));
                    cx.notify();
                }
            }));

        for (idx, &(val, label)) in options.iter().enumerate() {
            let selected = val == current_val;
            let on_sel = on_select.clone();
            let mut item = h_flex()
                .id(ElementId::Name(format!("sel-{key}-{idx}").into()))
                .w_full()
                .px_3p5()
                .py_2()
                .rounded_xl()
                .items_center()
                .justify_between()
                .gap_2()
                .text_xs()
                .cursor_pointer()
                .child(label);

            if selected {
                item = item
                    .bg(rgba(GTV_PILL_WHITE_RGBA))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgba(GTV_INK_DARK_RGBA))
                    .child(IconName::Check);
            } else {
                item = item
                    .bg(rgba(0x0000_0000))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                    .hover(|s| s.bg(rgba(0xFFFF_FF14)));
            }

            item = item.on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.open_setting_dropdown = None;
                this.dropdown_motion.clear(&format!("setting:{key}"));
                on_sel(this, val, cx);
            }));
            menu = menu.child(item);
        }

        // 使用 GPUI deferred + anchored 悬浮弹出，完全脱离文档流，绝不挤动下方设置行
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
                .with_priority(1),
            ),
        );
    }

    h_flex()
        .w_full()
        .px(px(24.))
        .py(px(18.))
        .gap_6()
        .items_center()
        .justify_between()
        .child(row_text_block(title, desc))
        .child(trigger_wrap)
        .into_any_element()
}

/// 折叠展开设置行（右侧 `>` 箭头）
fn settings_disclosure_row(
    view: &BeaverAppView,
    key: &'static str,
    title: &'static str,
    desc: impl Into<SharedString>,
    is_expanded: bool,
    expanded_body: Option<AnyElement>,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    let mut wrapper = v_flex().w_full().child(
        h_flex()
            .id(ElementId::Name(format!("disc-{key}").into()))
            .w_full()
            .px(px(24.))
            .py(px(18.))
            .gap_6()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .hover(|s| s.bg(rgba(0xFFFF_FF06)))
            .child(row_text_block(title, desc))
            .child(
                div()
                    .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                    .child(if is_expanded {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    }),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_setting_dropdown = None;
                if this.expanded_setting_disclosure == Some(key) {
                    this.expanded_setting_disclosure = None;
                    this.dropdown_motion.clear(&format!("disc:{key}"));
                } else {
                    this.expanded_setting_disclosure = Some(key);
                    this.dropdown_motion
                        .trigger(format!("disc:{key}"), Instant::now());
                }
                cx.notify();
            })),
    );

    if is_expanded
        && let Some(body) = expanded_body
    {
        let mut body_wrap = div().w_full().px(px(24.)).pb(px(18.)).overflow_hidden();
        if let Some((p, alpha)) = view
            .dropdown_motion
            .sample(&format!("disc:{key}"), Instant::now())
        {
            body_wrap = body_wrap
                .mt(px(-6.0 * (1.0 - p)))
                .max_h(px((320.0 * (0.10 + 0.90 * p)).max(16.0)))
                .opacity(alpha);
        }
        wrapper = wrapper.child(body_wrap.child(body));
    }

    wrapper.into_any_element()
}

/// 滑块设置行（左侧标题副标题，右侧白色极简滑块 + 固定宽度当前数值）
fn settings_slider_row(
    title: &'static str,
    desc: impl Into<SharedString>,
    slider_state: &Entity<SliderState>,
    value_text: String,
) -> AnyElement {
    h_flex()
        .w_full()
        .px(px(24.))
        .py(px(18.))
        .gap_6()
        .items_center()
        .justify_between()
        .child(row_text_block(title, desc))
        .child(
            h_flex()
                .items_center()
                .gap_4()
                .flex_shrink_0()
                .child(
                    div().w(px(210.)).child(
                        Slider::new(slider_state)
                            .horizontal()
                            .bg(rgba(0xFFFF_FFFF))
                            .text_color(rgba(0xFFFF_FFFF)),
                    ),
                )
                .child(
                    div()
                        .w(px(48.))
                        .text_right()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                        .child(value_text),
                ),
        )
        .into_any_element()
}

/// 参考图同款深色圆角文字操作按钮
fn settings_action_pill(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(36.))
        .px(px(18.))
        .rounded_full()
        .bg(rgba(SETTINGS_SELECT_BG_RGBA))
        .border_1()
        .border_color(rgba(0xFFFF_FF1E))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .text_sm()
        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0x282C_36FF)))
        .child(label)
}

/// 格式化磁盘缓存占用大小（严格对齐 `0B` / `12.4 MB` / `1.20 GB`）
fn format_cache_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    if bytes == 0 {
        "0B".to_string()
    } else if bytes < 1024 {
        format!("{bytes} B")
    } else if (bytes as f64) < MIB {
        format!("{:.1} KB", bytes as f64 / KIB)
    } else if (bytes as f64) < GIB {
        format!("{:.1} MB", bytes as f64 / MIB)
    } else {
        format!("{:.2} GB", bytes as f64 / GIB)
    }
}

/// 纯信息展示行
fn settings_info_row(title: &'static str, desc: impl Into<SharedString>, value: String) -> AnyElement {
    h_flex()
        .w_full()
        .px(px(24.))
        .py(px(18.))
        .gap_6()
        .items_center()
        .justify_between()
        .child(row_text_block(title, desc))
        .child(
            div()
                .px_3()
                .py_1()
                .rounded_full()
                .bg(rgba(0xFFFF_FF12))
                .text_xs()
                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                .child(value),
        )
        .into_any_element()
}

// ─────────────────────────────────────────────────────────────────────────────
// 各分类设置页面内容
// ─────────────────────────────────────────────────────────────────────────────

/// 通用 → 常规
fn render_general_tab(view: &mut BeaverAppView, cx: &mut Context<BeaverAppView>) -> AnyElement {
    const LANG_OPTS: &[(&str, &str)] = &[("zh-CN", "简体中文"), ("system", "跟随系统")];
    let cur_lang = if view.app_settings.ui_language == "system" {
        "system"
    } else {
        "zh-CN"
    };
    let cur_lang_label = if cur_lang == "system" {
        "跟随系统"
    } else {
        "简体中文"
    };

    let db_path = default_db_path();
    let data_cache_dir = default_data_cache_dir();
    let cache_dir = default_image_cache_dir();
    let player_cache_dir = view.app_settings.effective_player_cache_dir();

    const IMG_OPTS: &[(u64, &str)] = &[(256, "256 MB"), (512, "512 MB"), (1024, "1024 MB")];
    let img_label = match view.app_settings.image_cache_budget_mb {
        256 => "256 MB",
        1024 => "1024 MB",
        _ => "512 MB",
    };

    v_flex()
        .w_full()
        .gap_5()
        .child(settings_group_card(vec![
            settings_toggle_row(
                view,
                "gen-auto-rotate",
                "自动轮播首页封面",
                "开启后首页 Hero 剧照将每 7 秒自动平滑切换",
                view.app_settings.auto_rotate_hero,
                |this, cx| {
                    this.app_settings.auto_rotate_hero = !this.app_settings.auto_rotate_hero;
                    this.save_app_settings(None, cx);
                },
                cx,
            ),
            settings_select_row(
                "gen-lang",
                "界面语言",
                "选择 Beaver 客户端界面显示语言",
                cur_lang_label,
                LANG_OPTS,
                cur_lang,
                view,
                |this, val, cx| {
                    this.app_settings.ui_language = val.to_string();
                    this.save_app_settings(Some("界面语言偏好已保存"), cx);
                },
                cx,
            ),
            settings_toggle_row(
                view,
                "gen-tray",
                "启用系统托盘图标",
                "在 Windows 通知区域常驻托盘，支持左键唤醒主窗口与快捷打开设置",
                view.app_settings.enable_system_tray,
                |this, cx| {
                    this.app_settings.enable_system_tray = !this.app_settings.enable_system_tray;
                    this.save_app_settings(None, cx);
                },
                cx,
            ),
        ]))
        .child(settings_group_card(vec![
            settings_select_row(
                "cache-img-budget",
                "封面缓存上限",
                "超出配额时自动按 LRU 策略淘汰最旧封面",
                img_label,
                IMG_OPTS,
                view.app_settings.image_cache_budget_mb,
                view,
                |this, val, cx| {
                    this.app_settings.image_cache_budget_mb = val;
                    this.save_app_settings(Some("封面缓存上限已更新"), cx);
                },
                cx,
            ),
            settings_info_row(
                "本地数据库",
                "保存服务器、观看历史与个人设置（账号凭证本地加密）",
                db_path.to_string_lossy().into_owned(),
            ),
            settings_info_row(
                "数据缓存目录",
                "用于加速页面加载的本地数据缓存",
                data_cache_dir.to_string_lossy().into_owned(),
            ),
            settings_info_row(
                "图片缓存目录",
                "用于存放海报与剧照的本地图片缓存",
                cache_dir.to_string_lossy().into_owned(),
            ),
            settings_info_row(
                "播放器缓存目录",
                "用于存放视频缓冲文件",
                player_cache_dir.to_string_lossy().into_owned(),
            ),
        ]))
        .into_any_element()
}

/// 通用 → 媒体库（显示偏好与数据/图片缓存管理）
fn render_library_tab(view: &mut BeaverAppView, cx: &mut Context<BeaverAppView>) -> AnyElement {
    let filter_expanded = view.expanded_setting_disclosure == Some("daily-filter");
    let filter_body = if filter_expanded {
        Some(
            h_flex()
                .w_full()
                .gap_2p5()
                .items_center()
                .child(div().flex_1().child(Input::new(&view.recommend_filter_input)))
                .child(
                    gtv_primary_pill_btn("save-daily-filter", IconName::Check, "保存过滤词")
                        .on_click(cx.listener(|this, _, _, cx| {
                            let val = this.recommend_filter_input.read(cx).value().to_string();
                            this.app_settings.daily_recommend_filters = val;
                            this.save_app_settings(Some("已更新每日推荐过滤规则"), cx);
                        })),
                )
                .child(
                    gtv_secondary_pill_btn("clear-daily-filter", IconName::RefreshCw, "清空")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.recommend_filter_input.update(cx, |s, cx| {
                                s.set_value("", window, cx);
                            });
                            this.app_settings.daily_recommend_filters.clear();
                            this.save_app_settings(Some("已清空每日推荐过滤规则"), cx);
                        })),
                )
                .into_any_element(),
        )
    } else {
        None
    };

    const CLICK_OPTS: &[(SeriesClickAction, &str)] = &[
        (SeriesClickAction::Detail, "媒体详情"),
        (SeriesClickAction::Play, "立即播放"),
    ];
    const TITLE_OPTS: &[(DetailTitleStyle, &str)] = &[
        (DetailTitleStyle::PreferLogo, "优先显示 Logo"),
        (DetailTitleStyle::AlwaysText, "始终显示文字标题"),
    ];
    const CAST_OPTS: &[(CastAvatarStyle, &str)] = &[
        (CastAvatarStyle::Circle, "圆形"),
        (CastAvatarStyle::RoundedCard, "圆角卡片"),
    ];
    const EP_BG_OPTS: &[(EpisodeBackdropStyle, &str)] = &[
        (EpisodeBackdropStyle::PreferSeries, "优先整剧"),
        (EpisodeBackdropStyle::PreferEpisode, "优先单集"),
    ];

    let card_1 = settings_group_card(vec![
        settings_toggle_row(
            view,
            "lib-remember-tab",
            "记忆媒体库标签页",
            "开启后再次进入同一媒体库时，打开上次选中的标签页",
            view.app_settings.remember_library_tab,
            |this, cx| {
                this.app_settings.remember_library_tab = !this.app_settings.remember_library_tab;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_toggle_row(
            view,
            "lib-hide-rows",
            "隐藏媒体库",
            "开启后首页将不再显示媒体库分类横排行",
            view.app_settings.hide_library_rows,
            |this, cx| {
                this.app_settings.hide_library_rows = !this.app_settings.hide_library_rows;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_toggle_row(
            view,
            "lib-hide-continue",
            "隐藏继续观看",
            "开启后首页不再显示继续观看",
            view.app_settings.hide_continue_watching,
            |this, cx| {
                this.app_settings.hide_continue_watching =
                    !this.app_settings.hide_continue_watching;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_toggle_row(
            view,
            "lib-hide-recommend",
            "隐藏每日推荐",
            "开启后首页不再显示每日推荐与为你精选",
            view.app_settings.hide_daily_recommend,
            |this, cx| {
                this.app_settings.hide_daily_recommend = !this.app_settings.hide_daily_recommend;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_disclosure_row(
            view,
            "daily-filter",
            "每日推荐过滤",
            "符合过滤等级或类型的影片将不再出现在每日推荐中，多个请使用逗号或换行分隔",
            filter_expanded,
            filter_body,
            cx,
        ),
    ]);

    let card_2 = settings_group_card(vec![
        settings_select_row(
            "lib-series-click",
            "点击剧集海报时打开",
            "设置 Emby 和 Jellyfin 剧集默认打开的页面",
            view.app_settings.series_click_action.display_name(),
            CLICK_OPTS,
            view.app_settings.series_click_action,
            view,
            |this, val, cx| {
                this.app_settings.series_click_action = val;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_select_row(
            "lib-title-style",
            "详情页标题样式",
            "设置媒体详情页与首页 Hero 中片名和 Logo 的显示方式",
            view.app_settings.detail_title_style.display_name(),
            TITLE_OPTS,
            view.app_settings.detail_title_style,
            view,
            |this, val, cx| {
                this.app_settings.detail_title_style = val;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_select_row(
            "lib-cast-style",
            "演职人员样式",
            "设置详情页底部演职人员头像卡片的展示形态",
            view.app_settings.cast_avatar_style.display_name(),
            CAST_OPTS,
            view.app_settings.cast_avatar_style,
            view,
            |this, val, cx| {
                this.app_settings.cast_avatar_style = val;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_select_row(
            "lib-ep-bg",
            "单集详情页背景图",
            "设置单集详情页顶部背景优先显示整剧剧照还是单集截图",
            view.app_settings.episode_backdrop_style.display_name(),
            EP_BG_OPTS,
            view.app_settings.episode_backdrop_style,
            view,
            |this, val, cx| {
                this.app_settings.episode_backdrop_style = val;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
    ]);

    let (_, img_cache_bytes) = view.cache_stats;
    let (_, data_cache_bytes) = view.data_cache_stats;

    const TTL_OPTS: &[(u32, &str)] = &[
        (1, "1天"),
        (7, "7天"),
        (14, "14天"),
        (30, "30天"),
        (90, "90天"),
        (0, "永不过期"),
    ];
    let ttl_label = |days: u32| -> &'static str {
        TTL_OPTS
            .iter()
            .find(|(d, _)| *d == days)
            .map(|(_, l)| *l)
            .unwrap_or("30天")
    };

    let data_cache_usage_row = h_flex()
        .w_full()
        .px(px(24.))
        .py(px(18.))
        .gap_6()
        .items_center()
        .justify_between()
        .child(row_text_block("数据缓存", format_cache_bytes(data_cache_bytes)))
        .child(
            settings_action_pill("data-cache-clear-btn", "清空缓存").on_click(cx.listener(
                |this, _, _, cx| {
                    this.clear_data_cache(cx);
                },
            )),
        )
        .into_any_element();

    let img_cache_usage_row = h_flex()
        .w_full()
        .px(px(24.))
        .py(px(18.))
        .gap_6()
        .items_center()
        .justify_between()
        .child(row_text_block("图片缓存", format_cache_bytes(img_cache_bytes)))
        .child(
            settings_action_pill("img-cache-clear-btn", "清空缓存").on_click(cx.listener(
                |this, _, _, cx| {
                    this.clear_image_cache(cx);
                },
            )),
        )
        .into_any_element();

    let card_3 = settings_group_card(vec![
        settings_toggle_row(
            view,
            "cache-data-enabled",
            "数据缓存",
            "开启后在请求数据返回前先展示缓存数据",
            view.app_settings.data_cache_enabled,
            |this, cx| {
                this.app_settings.data_cache_enabled = !this.app_settings.data_cache_enabled;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_select_row(
            "cache-data-ttl",
            "数据缓存过期时间",
            "",
            ttl_label(view.app_settings.data_cache_ttl_days),
            TTL_OPTS,
            view.app_settings.data_cache_ttl_days,
            view,
            |this, val, cx| {
                this.app_settings.data_cache_ttl_days = val;
                this.save_app_settings(Some("数据缓存过期时间已更新"), cx);
            },
            cx,
        ),
        settings_select_row(
            "cache-img-ttl",
            "图片缓存过期时间",
            "",
            ttl_label(view.app_settings.image_cache_ttl_days),
            TTL_OPTS,
            view.app_settings.image_cache_ttl_days,
            view,
            |this, val, cx| {
                this.app_settings.image_cache_ttl_days = val;
                this.save_app_settings(Some("图片缓存过期时间已更新"), cx);
            },
            cx,
        ),
        data_cache_usage_row,
        img_cache_usage_row,
    ]);

    v_flex()
        .w_full()
        .gap_5()
        .child(card_1)
        .child(card_2)
        .child(card_3)
        .into_any_element()
}

/// 通用 → 备份与还原（PBKDF2-HMAC-SHA256 + Encrypt-then-MAC 本地与 WebDAV 加密备份）
fn render_backup_tab(view: &mut BeaverAppView, cx: &mut Context<BeaverAppView>) -> AnyElement {
    let backup_dir = beaver_core::backup_dir();
    let local_actions = v_flex()
        .w_full()
        .px(px(24.))
        .py(px(18.))
        .gap_3()
        .child(row_text_block(
            "加密配置备份与迁移",
            format!(
                "加密导出与还原个人设置及服务器列表 · 目录：{}",
                backup_dir.display()
            ),
        ))
        .child(Input::new(&view.backup_pass_input))
        .child(
            h_flex()
                .gap_2p5()
                .flex_wrap()
                .child(
                    gtv_primary_pill_btn("backup-enc-export", IconName::Check, "加密导出至本地")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.export_encrypted_backup(cx);
                        })),
                )
                .child(
                    gtv_secondary_pill_btn(
                        "backup-enc-import",
                        IconName::RefreshCw,
                        "从本地加密还原",
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.import_encrypted_backup(cx);
                    })),
                ),
        )
        .into_any_element();

    let webdav_card = v_flex()
        .w_full()
        .px(px(24.))
        .py(px(18.))
        .gap_3()
        .child(row_text_block(
            "WebDAV 云端加密同步",
            "兼容坚果云 / 群晖 / 飞牛 / Nextcloud，密码本地加密保存",
        ))
        .child(Input::new(&view.webdav_url_input))
        .child(
            h_flex()
                .w_full()
                .gap_2p5()
                .child(div().flex_1().child(Input::new(&view.webdav_user_input)))
                .child(div().flex_1().child(Input::new(&view.webdav_pass_input))),
        )
        .child(
            h_flex()
                .gap_2p5()
                .flex_wrap()
                .child(
                    gtv_secondary_pill_btn("dav-save", IconName::Check, "保存 WebDAV 配置")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save_webdav_config(cx);
                        })),
                )
                .child(
                    gtv_primary_pill_btn("dav-upload", IconName::Check, "上传加密备份").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.webdav_upload_backup(cx);
                        }),
                    ),
                )
                .child(
                    gtv_secondary_pill_btn("dav-restore", IconName::RefreshCw, "从 WebDAV 还原")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.webdav_restore_backup(cx);
                        })),
                ),
        )
        .into_any_element();

    v_flex()
        .w_full()
        .gap_5()
        .child(settings_group_card(vec![local_actions]))
        .child(settings_group_card(vec![webdav_card]))
        .into_any_element()
}

/// 通用 → 同步（Trakt / Simkl / WeTrakr DPAPI 加密凭证与离线重试队列）
fn render_sync_tab(view: &mut BeaverAppView, cx: &mut Context<BeaverAppView>) -> AnyElement {
    const THRESH_OPTS: &[(u8, &str)] = &[(80, "80%"), (85, "85%"), (90, "90%")];
    let cur_thresh_label = match view.app_settings.sync_threshold_pct {
        80 => "80%",
        90 => "90%",
        _ => "85%",
    };

    let rows: Vec<AnyElement> = vec![
        settings_toggle_row(
            view,
            "sync-auto",
            "自动同步观影进度",
            "播放时自动将进度同步到已绑定账号",
            view.app_settings.sync_auto_scrobble,
            |this, cx| {
                this.app_settings.sync_auto_scrobble = !this.app_settings.sync_auto_scrobble;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_select_row(
            "sync-thresh",
            "观影完成判定阈值",
            "播放进度达到该比例时标记为已看并触发记录同步",
            cur_thresh_label,
            THRESH_OPTS,
            view.app_settings.sync_threshold_pct,
            view,
            |this, val, cx| {
                this.app_settings.sync_threshold_pct = val;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        h_flex()
            .w_full()
            .px(px(24.))
            .py(px(18.))
            .gap_6()
            .items_center()
            .justify_between()
            .child(row_text_block(
                "同步重试队列",
                format!("当前待重试记录：{} 条（后台自动重试）", view.sync_outbox_count),
            ))
            .child(
                gtv_secondary_pill_btn("sync-flush-now", IconName::RefreshCw, "立即重试")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.flush_sync_outbox_now(cx);
                    })),
            )
            .into_any_element(),
    ];

    let mut account_rows: Vec<AnyElement> = Vec::new();
    for &kind in SyncProviderKind::ALL {
        let existing = view.sync_accounts.iter().find(|a| a.provider == kind);
        let key: &'static str = match kind {
            SyncProviderKind::Trakt => "sync-trakt",
            SyncProviderKind::Simkl => "sync-simkl",
            SyncProviderKind::WeTrakr => "sync-wetrakr",
        };
        let status_desc = match existing {
            Some(acc) => format!(
                "已绑定 · 上次同步：{}",
                acc.last_sync_at.as_deref().unwrap_or("尚未同步")
            ),
            None => "尚未绑定，展开填写 Access Token / API Key".to_string(),
        };
        let expanded = view.expanded_setting_disclosure == Some(key);
        let body = if expanded {
            Some(
                v_flex()
                    .w_full()
                    .gap_2p5()
                    .child(Input::new(&view.sync_token_input))
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2p5()
                            .child(div().flex_1().child(Input::new(&view.sync_apikey_input)))
                            .child(div().flex_1().child(Input::new(&view.sync_endpoint_input))),
                    )
                    .child(
                        h_flex()
                            .gap_2p5()
                            .child(
                                gtv_primary_pill_btn(
                                    match kind {
                                        SyncProviderKind::Trakt => "sync-save-trakt",
                                        SyncProviderKind::Simkl => "sync-save-simkl",
                                        SyncProviderKind::WeTrakr => "sync-save-wetrakr",
                                    },
                                    IconName::Check,
                                    "加密保存绑定",
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.save_sync_account(kind, cx);
                                })),
                            )
                            .when(existing.is_some(), |d| {
                                d.child(
                                    gtv_secondary_pill_btn(
                                        match kind {
                                            SyncProviderKind::Trakt => "sync-del-trakt",
                                            SyncProviderKind::Simkl => "sync-del-simkl",
                                            SyncProviderKind::WeTrakr => "sync-del-wetrakr",
                                        },
                                        IconName::X,
                                        "解除绑定",
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.delete_sync_account(kind, cx);
                                    })),
                                )
                            }),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        account_rows.push(settings_disclosure_row(
            view,
            key,
            kind.display_name(),
            status_desc,
            expanded,
            body,
            cx,
        ));
    }

    v_flex()
        .w_full()
        .gap_5()
        .child(settings_group_card(rows))
        .child(settings_group_card(account_rows))
        .into_any_element()
}

/// 通用 → 网络
fn render_network_tab(view: &mut BeaverAppView, cx: &mut Context<BeaverAppView>) -> AnyElement {
    let sys_proxy = detect_windows_system_proxy().unwrap_or_else(|| "未检测到系统代理".into());
    const IDENTITY_OPTS: &[(RequestIdentity, &str)] = &[
        (RequestIdentity::Hills, "Hills"),
        (RequestIdentity::Beaver, "Beaver"),
    ];
    let identity_desc = match view.app_settings.request_identity {
        RequestIdentity::Hills => "向媒体服务器发送 Hills Windows/1.7.3 客户端标识（默认）",
        RequestIdentity::Beaver => concat!(
            "向媒体服务器发送 Beaver/",
            env!("CARGO_PKG_VERSION"),
            " 原生客户端标识"
        ),
    };
    const PROXY_OPTS: &[(ProxyMode, &str)] = &[
        (ProxyMode::Direct, "直连"),
        (ProxyMode::System, "系统代理"),
        (ProxyMode::Custom, "自定义代理"),
    ];
    const TIMEOUT_OPTS: &[(u8, &str)] = &[(3, "3 秒"), (5, "5 秒"), (10, "10 秒")];
    let cur_timeout_label = match view.app_settings.route_ping_timeout_sec {
        3 => "3 秒",
        10 => "10 秒",
        _ => "5 秒",
    };

    settings_group_card(vec![
        settings_select_row(
            "net-request-identity",
            "请求身份",
            identity_desc,
            view.app_settings.request_identity.display_name(),
            IDENTITY_OPTS,
            view.app_settings.request_identity,
            view,
            |this, val, cx| {
                this.app_settings.request_identity = val;
                this.services.http_pool.set_request_identity(val);
                let msg = format!("请求身份已切换为 {}（即时生效）", val.display_name());
                this.save_app_settings(Some(&msg), cx);
            },
            cx,
        ),
        settings_info_row("当前系统代理", "自动读取 Windows 系统代理设置", sys_proxy),
        settings_select_row(
            "net-global-proxy",
            "全局默认代理策略",
            "新建服务器默认使用的代理分流模式",
            view.app_settings.global_proxy_mode.display_name(),
            PROXY_OPTS,
            view.app_settings.global_proxy_mode,
            view,
            |this, val, cx| {
                this.app_settings.global_proxy_mode = val;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_select_row(
            "net-ping-timeout",
            "多线路测速超时",
            "并发测速时单条线路的最长等待时间",
            cur_timeout_label,
            TIMEOUT_OPTS,
            view.app_settings.route_ping_timeout_sec,
            view,
            |this, val, cx| {
                this.app_settings.route_ping_timeout_sec = val;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_toggle_row(
            view,
            "net-strm-strip",
            "STRM 跨域重定向剥离令牌",
            "跟随 302 跳转至网盘/CDN 域名时自动剥离服务器 Token 防止泄露",
            view.app_settings.strm_strip_cross_origin_token,
            |this, cx| {
                this.app_settings.strm_strip_cross_origin_token =
                    !this.app_settings.strm_strip_cross_origin_token;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
    ])
    .into_any_element()
}

/// 播放器 → 默认与交互
fn render_player_interaction_tab(
    view: &mut BeaverAppView,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    const HIDE_OPTS: &[(u8, &str)] = &[
        (2, "2 秒"),
        (3, "3 秒"),
        (5, "5 秒"),
        (0, "不自动隐藏"),
    ];
    let hide_label = match view.app_settings.osd_auto_hide_sec {
        0 => "不自动隐藏",
        2 => "2 秒",
        5 => "5 秒",
        _ => "3 秒",
    };
    const SPEED_OPTS: &[(&str, &str)] = &[
        ("0.75x", "0.75x"),
        ("1.0x", "1.0x"),
        ("1.25x", "1.25x"),
        ("1.5x", "1.5x"),
        ("2.0x", "2.0x"),
    ];
    let cur_speed = SPEED_OPTS
        .iter()
        .find(|(v, _)| *v == view.app_settings.default_speed.as_str())
        .map(|(v, _)| *v)
        .unwrap_or("1.0x");

    settings_group_card(vec![
        settings_select_row(
            "pi-hide-sec",
            "控制栏自动隐藏延迟",
            "播放中无鼠标与键盘操作后自动收起顶栏与底栏",
            hide_label,
            HIDE_OPTS,
            view.app_settings.osd_auto_hide_sec,
            view,
            |this, val, cx| {
                this.app_settings.osd_auto_hide_sec = val;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_toggle_row(
            view,
            "pi-click-pause",
            "单击视频画面暂停 / 播放",
            "按住画面拖动仍可移动无边框窗口，双击切换全屏",
            view.app_settings.click_canvas_pause,
            |this, cx| {
                this.app_settings.click_canvas_pause = !this.app_settings.click_canvas_pause;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_toggle_row(
            view,
            "pi-wake-lock",
            "播放时阻止系统休眠与息屏",
            "播放期间保持屏幕常亮，暂停或退出后自动恢复",
            view.app_settings.prevent_sleep,
            |this, cx| {
                this.app_settings.prevent_sleep = !this.app_settings.prevent_sleep;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_select_row(
            "pi-speed",
            "默认播放倍速",
            "新打开媒体时的初始播放速度",
            cur_speed,
            SPEED_OPTS,
            cur_speed,
            view,
            |this, val, cx| {
                this.app_settings.default_speed = val.to_string();
                this.save_app_settings(None, cx);
            },
            cx,
        ),
    ])
    .into_any_element()
}

/// 播放器 → 播放配置（对照 HillsLite 完整 6 组卡片：渲染解码 / 启动与语言 / 片头片尾 / 选源与进度条 / 兼容开关 / 自定义配置与日志）
fn render_player_config_tab(
    view: &mut BeaverAppView,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    const VO_OPTS: &[(VideoOutputDriver, &str)] = &[
        (VideoOutputDriver::GpuNext, "gpu-next"),
        (VideoOutputDriver::Gpu, "gpu"),
    ];
    const BACKEND_OPTS: &[(VideoBackend, &str)] = &[
        (VideoBackend::D3d11, "D3D11"),
        (VideoBackend::Vulkan, "Vulkan"),
    ];
    const HDR_OPTS: &[(HdrMode, &str)] = &[
        (HdrMode::AutoPassthrough, "自动 HDR"),
        (HdrMode::ForceSdrToneMap, "普通屏幕优化"),
    ];
    const A4K_OPTS: &[(Anime4kPreset, &str)] = &[
        (Anime4kPreset::Off, "关闭"),
        (Anime4kPreset::ModeAFast, "清晰修复（流畅）"),
        (Anime4kPreset::ModeAHq, "清晰修复（高画质）"),
        (Anime4kPreset::ModeBFast, "柔和增强（流畅）"),
        (Anime4kPreset::ModeCHq, "超分降噪（高画质）"),
    ];
    const HWDEC_OPTS: &[(&str, &str)] = &[
        ("auto-safe", "自动安全 (auto-safe)"),
        ("d3d11va", "D3D11VA 硬解"),
        ("vulkan", "Vulkan 硬解"),
        ("no", "仅软解"),
    ];
    const AUDIO_LANG_OPTS: &[(&str, &str)] = &[
        ("default", "默认"),
        ("zh", "中文"),
        ("ja", "日语"),
        ("en", "英语"),
        ("ko", "韩语"),
    ];
    const SUB_LANG_OPTS: &[(&str, &str)] = &[
        ("default", "默认"),
        ("off", "关闭"),
        ("zh", "中文"),
        ("zh-hans", "简体中文"),
        ("zh-hant", "繁体中文"),
        ("en", "英语"),
        ("ja", "日语"),
    ];
    const SUB2_LANG_OPTS: &[(&str, &str)] = &[
        ("off", "关闭"),
        ("zh-hans", "简体中文"),
        ("zh-hant", "繁体中文"),
        ("en", "英语"),
        ("ja", "日语"),
    ];
    const SKIP_MODE_OPTS: &[(SkipMarkerMode, &str)] = &[
        (SkipMarkerMode::Off, "关闭"),
        (SkipMarkerMode::Manual, "手动按钮"),
        (SkipMarkerMode::Auto, "自动跳过"),
    ];

    let cur_hwdec = HWDEC_OPTS
        .iter()
        .find(|(v, _)| *v == view.app_settings.hwdec_mode.as_str())
        .copied()
        .unwrap_or(("auto-safe", "自动安全 (auto-safe)"));
    let cur_audio_lang = AUDIO_LANG_OPTS
        .iter()
        .find(|(v, _)| *v == view.app_settings.preferred_audio_lang.as_str())
        .copied()
        .unwrap_or(("default", "默认"));
    let cur_sub_lang = SUB_LANG_OPTS
        .iter()
        .find(|(v, _)| *v == view.app_settings.preferred_subtitle_lang.as_str())
        .copied()
        .unwrap_or(("default", "默认"));
    let cur_sub2_lang = SUB2_LANG_OPTS
        .iter()
        .find(|(v, _)| *v == view.app_settings.preferred_secondary_subtitle_lang.as_str())
        .copied()
        .unwrap_or(("off", "关闭"));

    // 动态构建 D3D11 GPU 选项列表
    let mut gpu_opts: Vec<(String, String)> = vec![(String::new(), "自动".to_string())];
    for name in &view.available_d3d11_gpus {
        gpu_opts.push((name.clone(), name.clone()));
    }
    let gpu_label = if view.app_settings.d3d11_adapter.trim().is_empty() {
        "自动".to_string()
    } else {
        view.app_settings.d3d11_adapter.clone()
    };
    let cur_gpu_val = view.app_settings.d3d11_adapter.clone();

    let card1 = settings_group_card(vec![
        settings_select_row(
            "pc-vo",
            "视频输出驱动",
            "修改默认视频输出驱动（新起播窗口生效）",
            view.app_settings.vo_driver.display_name(),
            VO_OPTS,
            view.app_settings.vo_driver,
            view,
            |this, val, cx| {
                this.app_settings.vo_driver = val;
                this.save_app_settings(Some("视频输出驱动已保存"), cx);
            },
            cx,
        ),
        settings_select_row(
            "pc-backend",
            "视频渲染后端",
            "libmpv gpu-api，新起播窗口立即生效",
            view.app_settings.video_backend.display_name(),
            BACKEND_OPTS,
            view.app_settings.video_backend,
            view,
            |this, val, cx| {
                this.app_settings.video_backend = val;
                this.save_app_settings(Some("渲染后端偏好已保存"), cx);
            },
            cx,
        ),
        settings_select_row_dynamic(
            "pc-gpu",
            "D3D11 渲染 GPU",
            "指定 D3D11 视频渲染使用的 GPU（双显卡本可手动指定）",
            gpu_label,
            gpu_opts,
            cur_gpu_val,
            view,
            |this, val, cx| {
                this.app_settings.d3d11_adapter = val;
                this.save_app_settings(Some("D3D11 渲染 GPU 已保存"), cx);
            },
            cx,
        ),
        settings_select_row(
            "pc-hwdec",
            "解码方式",
            "推荐保持 auto-safe 以兼顾兼容性与功耗",
            cur_hwdec.1,
            HWDEC_OPTS,
            cur_hwdec.0,
            view,
            |this, val, cx| {
                this.app_settings.hwdec_mode = val.to_string();
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_select_row(
            "pc-quality",
            "默认播放画质",
            "默认原画直连播放；弱网环境下可切换为服务端转码码率",
            view.app_settings.default_playback_quality.display_name(),
            &[
                (PlaybackQuality::Original, "原画（直连）"),
                (PlaybackQuality::Transcode20M, "1080p · 20 Mbps"),
                (PlaybackQuality::Transcode10M, "1080p · 10 Mbps"),
                (PlaybackQuality::Transcode4M, "1080p · 4 Mbps"),
                (PlaybackQuality::Transcode2M, "720p · 2 Mbps"),
            ],
            view.app_settings.default_playback_quality,
            view,
            |this, val, cx| {
                this.app_settings.default_playback_quality = val;
                this.active_playback_quality = val;
                this.save_app_settings(Some(&format!("默认画质已切换为 {}", val.display_name())), cx);
            },
            cx,
        ),
        settings_select_row(
            "pc-hdr",
            "HDR 色彩模式",
            "HDR 显示器建议选自动 HDR；普通屏幕看片发灰发暗时切换为普通屏幕优化",
            view.app_settings.hdr_mode.display_name(),
            HDR_OPTS,
            view.app_settings.hdr_mode,
            view,
            |this, val, cx| {
                this.app_settings.hdr_mode = val;
                this.save_app_settings(Some("HDR 色彩模式已保存"), cx);
            },
            cx,
        ),
        settings_select_row(
            "pc-a4k",
            "默认 Anime4K 超分着色器",
            "内置官方 GLSL 着色器链，播放中亦可随时热切换",
            view.app_settings.anime4k_preset.display_name(),
            A4K_OPTS,
            view.app_settings.anime4k_preset,
            view,
            |this, val, cx| {
                this.app_settings.anime4k_preset = val;
                this.save_app_settings(Some("Anime4K 默认预设已保存"), cx);
            },
            cx,
        ),
    ]);

    let card2 = settings_group_card(vec![
        settings_toggle_row(
            view,
            "pc-start-fs",
            "播放时默认全屏",
            "开启后点击播放将默认以全屏启动播放器",
            view.app_settings.start_fullscreen,
            |this, cx| {
                this.app_settings.start_fullscreen = !this.app_settings.start_fullscreen;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_toggle_row(
            view,
            "pc-hide-main",
            "播放时隐藏主界面",
            "开启后播放期间自动隐藏主窗口，退出播放器后恢复",
            view.app_settings.hide_main_on_play,
            |this, cx| {
                this.app_settings.hide_main_on_play = !this.app_settings.hide_main_on_play;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_select_row(
            "pc-pref-audio",
            "首选音频语言",
            "详情页与起播时优先选中所选音频语言",
            cur_audio_lang.1,
            AUDIO_LANG_OPTS,
            cur_audio_lang.0,
            view,
            |this, val, cx| {
                this.app_settings.preferred_audio_lang = val.to_string();
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_select_row(
            "pc-pref-sub",
            "首选字幕语言",
            "详情页与起播时优先选中所选主字幕语言",
            cur_sub_lang.1,
            SUB_LANG_OPTS,
            cur_sub_lang.0,
            view,
            |this, val, cx| {
                this.app_settings.preferred_subtitle_lang = val.to_string();
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_toggle_row(
            view,
            "pc-sub2-on",
            "次字幕",
            "开启后媒体详情页将显示并加载次字幕选项（与字幕样式页双字幕联动）",
            view.app_settings.dual_subtitle,
            |this, cx| {
                this.app_settings.dual_subtitle = !this.app_settings.dual_subtitle;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_select_row(
            "pc-pref-sub2",
            "首选次字幕语言",
            "开启次字幕后优先选中所选副字幕语言",
            cur_sub2_lang.1,
            SUB2_LANG_OPTS,
            cur_sub2_lang.0,
            view,
            |this, val, cx| {
                this.app_settings.preferred_secondary_subtitle_lang = val.to_string();
                this.save_app_settings(None, cx);
            },
            cx,
        ),
    ]);

    let card3 = settings_group_card(vec![
        settings_select_row(
            "pc-srv-skip",
            "服务器标记",
            "使用 Emby / Jellyfin 服务器提供的片头片尾标记",
            view.app_settings.server_skip_mode.display_name(),
            SKIP_MODE_OPTS,
            view.app_settings.server_skip_mode,
            view,
            |this, val, cx| {
                this.app_settings.server_skip_mode = val;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_select_row(
            "pc-introdb-skip",
            "TheIntroDB / IntroDB 标记",
            "服务器缺少片头片尾标记时，尝试从在线数据源获取",
            view.app_settings.introdb_skip_mode.display_name(),
            SKIP_MODE_OPTS,
            view.app_settings.introdb_skip_mode,
            view,
            |this, val, cx| {
                this.app_settings.introdb_skip_mode = val;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
    ]);

    let card4 = settings_group_card(vec![
        settings_disclosure_row(
            view,
            "pc-pref-ver",
            "首选版本",
            "优先选中所输入版本，多个规则用逗号或换行分隔，正则以 \"/\" 开头 \"/\" 结尾",
            view.expanded_setting_disclosure == Some("pc-pref-ver"),
            if view.expanded_setting_disclosure == Some("pc-pref-ver") {
                Some(
                    h_flex()
                        .w_full()
                        .gap_2p5()
                        .items_center()
                        .child(div().flex_1().child(Input::new(&view.preferred_version_input)))
                        .child(
                            gtv_primary_pill_btn("save-pref-ver", IconName::Check, "保存")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app_settings.preferred_version_rules =
                                        this.preferred_version_input.read(cx).value().to_string();
                                    this.save_app_settings(Some("首选版本规则已保存"), cx);
                                })),
                        )
                        .into_any_element(),
                )
            } else {
                None
            },
            cx,
        ),
        settings_toggle_row(
            view,
            "pc-trickplay",
            "进度缩略图（需要服务器支持）",
            "开启后悬停或拖动进度条时将显示真实视频画面缩略图",
            view.app_settings.show_trickplay_thumbnails,
            |this, cx| {
                this.app_settings.show_trickplay_thumbnails =
                    !this.app_settings.show_trickplay_thumbnails;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_toggle_row(
            view,
            "pc-chapters",
            "显示章节标记",
            "开启后，存在章节信息的媒体将在播放器进度条上显示章节刻度",
            view.app_settings.show_chapter_markers,
            |this, cx| {
                this.app_settings.show_chapter_markers = !this.app_settings.show_chapter_markers;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_toggle_row(
            view,
            "pc-remember-scale",
            "记忆缩放模式",
            "开启后播放视频时自动恢复上次使用的画面缩放模式",
            view.app_settings.remember_scale_mode,
            |this, cx| {
                this.app_settings.remember_scale_mode = !this.app_settings.remember_scale_mode;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
    ]);

    let card5 = settings_group_card(vec![
        settings_toggle_row(
            view,
            "pc-lowq",
            "低质量视频解码",
            "以更低质量换取更高解码性能，适合老旧低配设备（会明显降低画质）",
            view.app_settings.low_quality_decode,
            |this, cx| {
                this.app_settings.low_quality_decode = !this.app_settings.low_quality_decode;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_toggle_row(
            view,
            "pc-stereo",
            "强制输出立体声",
            "双声道系统播多声道影片出现部分声道无声时可开启修复",
            view.app_settings.force_stereo_audio,
            |this, cx| {
                this.app_settings.force_stereo_audio = !this.app_settings.force_stereo_audio;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_toggle_row(
            view,
            "pc-stretch-sub",
            "强制拉伸图形字幕到缩放分辨率",
            "视频比例与 PGS/SUP 图形字幕比例不一致时可开启修复",
            view.app_settings.stretch_image_subs,
            |this, cx| {
                this.app_settings.stretch_image_subs = !this.app_settings.stretch_image_subs;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
    ]);

    let mpv_conf_row = h_flex()
        .w_full()
        .px(px(24.))
        .py(px(18.))
        .gap_6()
        .items_center()
        .justify_between()
        .child(row_text_block("编辑 mpv.conf", "自定义 mpv 参数（保存后下次播放生效）"))
        .child(
            settings_action_pill("pc-edit-mpv-conf", "在编辑器中打开").on_click(cx.listener(
                |this, _, _, cx| {
                    this.open_mpv_conf_in_editor(cx);
                },
            )),
        )
        .into_any_element();

    let input_conf_row = h_flex()
        .w_full()
        .px(px(24.))
        .py(px(18.))
        .gap_6()
        .items_center()
        .justify_between()
        .child(row_text_block("编辑 input.conf", "自定义播放器快捷键（保存后下次播放生效）"))
        .child(
            settings_action_pill("pc-edit-input-conf", "在编辑器中打开").on_click(cx.listener(
                |this, _, _, cx| {
                    this.open_input_conf_in_editor(cx);
                },
            )),
        )
        .into_any_element();

    let card6 = settings_group_card(vec![mpv_conf_row, input_conf_row]);

    let log_dir_text = mpv_logs_dir().to_string_lossy().into_owned();
    let log_dir_row = h_flex()
        .w_full()
        .px(px(24.))
        .py(px(18.))
        .gap_6()
        .items_center()
        .justify_between()
        .child(row_text_block("播放器日志路径", log_dir_text))
        .child(
            settings_action_pill("pc-open-log-dir", "打开文件夹").on_click(cx.listener(
                |this, _, _, cx| {
                    this.open_mpv_logs_folder(cx);
                },
            )),
        )
        .into_any_element();

    let card7 = settings_group_card(vec![
        settings_toggle_row(
            view,
            "pc-enable-log",
            "开启播放器日志记录",
            "开启后会将 libmpv 运行日志写入便携数据目录便于排查解码问题",
            view.app_settings.enable_mpv_log,
            |this, cx| {
                this.app_settings.enable_mpv_log = !this.app_settings.enable_mpv_log;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        log_dir_row,
    ]);

    v_flex()
        .w_full()
        .gap_4()
        .child(card1)
        .child(card2)
        .child(card3)
        .child(card4)
        .child(card5)
        .child(card6)
        .child(card7)
        .into_any_element()
}

/// 播放器 → 播放缓存（1:1 对齐参考图 6 行单分组卡片，方案 A）
fn render_player_cache_tab(
    view: &mut BeaverAppView,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    let effective_dir = view
        .app_settings
        .effective_player_cache_dir()
        .to_string_lossy()
        .into_owned();
    let cache_usage_text = format_cache_bytes(view.player_cache_bytes);

    let dir_row = h_flex()
        .w_full()
        .px(px(24.))
        .py(px(18.))
        .gap_6()
        .items_center()
        .justify_between()
        .child(row_text_block("磁盘缓存目录", effective_dir))
        .child(
            settings_action_pill("cache-pick-dir-btn", "选择文件夹").on_click(cx.listener(
                |this, _, _, cx| {
                    this.pick_player_cache_dir(cx);
                },
            )),
        )
        .into_any_element();

    let usage_row = h_flex()
        .w_full()
        .px(px(24.))
        .py(px(18.))
        .gap_6()
        .items_center()
        .justify_between()
        .child(row_text_block("磁盘缓存", cache_usage_text))
        .child(
            settings_action_pill("player-cache-clear-btn", "清空缓存").on_click(cx.listener(
                |this, _, _, cx| {
                    this.clear_player_cache(cx);
                },
            )),
        )
        .into_any_element();

    settings_group_card(vec![
        settings_toggle_row(
            view,
            "cache-preload-next",
            "预加载",
            "当前集缓存完毕后，预加载下一集部分内容。预加载会自动使用磁盘缓存。磁盘缓存大小设为 0 时，缓存将在播放器退出后清理。",
            view.app_settings.preload_next_episode,
            |this, cx| {
                this.app_settings.preload_next_episode = !this.app_settings.preload_next_episode;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_slider_row(
            "最大缓存大小（MB）",
            "当最大缓存大小或时间到达阈值后将不再进行缓存",
            &view.cache_max_mb_slider,
            view.app_settings.player_cache_max_mb.to_string(),
        ),
        settings_slider_row(
            "最大缓存时长（秒）",
            "当最大缓存大小或时间到达阈值后将不再进行缓存",
            &view.cache_max_secs_slider,
            view.app_settings.player_cache_max_secs.to_string(),
        ),
        settings_slider_row(
            "最大磁盘缓存大小（GB）",
            "已缓存的视频将存入磁盘，当再次加载时优先从磁盘加载",
            &view.disk_cache_gb_slider,
            view.app_settings.player_disk_cache_gb.to_string(),
        ),
        dir_row,
        usage_row,
    ])
    .into_any_element()
}

/// 播放器 → 字幕样式（支持预设槽位 1/2、字体、大小、位置、描边、阴影、缩放、粗体与 ASS 覆盖模式）
fn render_subtitle_style_tab(
    view: &mut BeaverAppView,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    let active_slot = view.app_settings.subtitle_active_preset.min(1);
    let active = view.app_settings.active_subtitle_preset().normalized();

    let font_options: Vec<(String, String)> = if view.open_setting_dropdown == Some("sub-font") {
        view.ensure_installed_fonts(cx)
            .into_iter()
            .map(|f| (f.clone(), f))
            .collect()
    } else {
        vec![(active.font_family.clone(), active.font_family.clone())]
    };

    const ASS_OPTS: &[(SubAssOverride, &str)] = &[
        (SubAssOverride::No, "No"),
        (SubAssOverride::Yes, "Yes"),
        (SubAssOverride::Scale, "Scale"),
        (SubAssOverride::Force, "Force"),
        (SubAssOverride::Strip, "Strip"),
    ];

    let preset_row = h_flex()
        .w_full()
        .px(px(24.))
        .py(px(18.))
        .gap_6()
        .items_center()
        .justify_between()
        .child(row_text_block(
            "当前字幕预设",
            "提供 1 / 2 两套独立字幕样式槽位，播放器内可实时切换",
        ))
        .child(
            h_flex()
                .p(px(3.))
                .rounded_full()
                .bg(rgba(SETTINGS_SELECT_BG_RGBA))
                .border_1()
                .border_color(rgba(0xFFFF_FF1E))
                .gap_1()
                .flex_shrink_0()
                .children([0u8, 1u8].into_iter().map(|slot| {
                    let selected = active_slot == slot;
                    let mut pill = div()
                        .id(ElementId::Name(format!("sub-set-slot-{slot}").into()))
                        .h(px(32.))
                        .px(px(16.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .child(format!("预设 {}", slot + 1));
                    if selected {
                        pill = pill
                            .bg(rgba(GTV_PILL_WHITE_RGBA))
                            .text_color(rgba(GTV_INK_DARK_RGBA));
                    } else {
                        pill = pill
                            .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                            .hover(|s| s.text_color(rgba(GTV_TEXT_PRIMARY_RGBA)));
                    }
                    pill.on_click(cx.listener(move |this, _, window, cx| {
                        this.open_setting_dropdown = None;
                        this.app_settings.subtitle_active_preset = slot;
                        let cur = this.app_settings.active_subtitle_preset().normalized();
                        this.app_settings.protect_ass_effects =
                            cur.ass_override == SubAssOverride::No;
                        this.sync_subtitle_sliders(window, cx);
                        this.save_app_settings(
                            Some(&format!("已切换至字幕预设 {}", slot + 1)),
                            cx,
                        );
                    }))
                })),
        )
        .into_any_element();

    let style_card = settings_group_card(vec![
        preset_row,
        settings_select_row_dynamic(
            "sub-font",
            "字幕字体",
            "用于渲染纯文本字幕及强制覆盖模式下的字幕字体",
            active.font_family.clone(),
            font_options,
            active.font_family.clone(),
            view,
            |this, val, cx| {
                this.app_settings.active_subtitle_preset_mut().font_family = val;
                this.save_app_settings(Some("字幕字体已更新"), cx);
            },
            cx,
        ),
        settings_slider_row(
            "字幕大小",
            "基础字体字号（默认 40）",
            &view.sub_font_size_slider,
            active.font_size.to_string(),
        ),
        settings_slider_row(
            "字幕位置",
            "垂直位置百分比，越小越靠上（默认 100）",
            &view.sub_pos_slider,
            active.pos.to_string(),
        ),
        settings_slider_row(
            "字幕描边",
            "文字外描边粗细（默认 3）",
            &view.sub_border_size_slider,
            active.border_size.to_string(),
        ),
        settings_slider_row(
            "字幕阴影偏移",
            "文字阴影投影距离（默认 0）",
            &view.sub_shadow_offset_slider,
            active.shadow_offset.to_string(),
        ),
        settings_slider_row(
            "字幕缩放",
            "整体字幕缩放倍率（默认 1.0x）",
            &view.sub_scale_slider,
            active.scale_label(),
        ),
        settings_toggle_row(
            view,
            "sub-bold",
            "粗体",
            "加粗显示纯文本或覆盖模式字幕",
            active.bold,
            |this, cx| {
                let p = this.app_settings.active_subtitle_preset_mut();
                p.bold = !p.bold;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_select_row(
            "sub-ass-override",
            "强制覆盖 ASS/SSA 字幕",
            active.ass_override.description(),
            active.ass_override.display_name(),
            ASS_OPTS,
            active.ass_override,
            view,
            |this, val, cx| {
                this.app_settings.active_subtitle_preset_mut().ass_override = val;
                this.app_settings.protect_ass_effects = val == SubAssOverride::No;
                this.save_app_settings(Some("ASS/SSA 覆盖模式已更新"), cx);
            },
            cx,
        ),
    ]);

    let extra_card = settings_group_card(vec![settings_toggle_row(
        view,
        "sub-dual",
        "默认开启双字幕模式",
        "可在播放器「字幕」抽屉中同时选择主字幕与副字幕",
        view.app_settings.dual_subtitle,
        |this, cx| {
            this.app_settings.dual_subtitle = !this.app_settings.dual_subtitle;
            this.save_app_settings(None, cx);
        },
        cx,
    )]);

    v_flex()
        .w_full()
        .gap_5()
        .child(style_card)
        .child(extra_card)
        .into_any_element()
}

/// 播放器 → 在线字幕源
fn render_online_subtitles_tab(
    view: &mut BeaverAppView,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    settings_group_card(vec![
        settings_toggle_row(
            view,
            "osub-server",
            "启用服务端远程字幕",
            "优先使用 Emby / Jellyfin / 飞牛挂载的独立鉴权字幕轨",
            view.app_settings.online_sub_server,
            |this, cx| {
                this.app_settings.online_sub_server = !this.app_settings.online_sub_server;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_toggle_row(
            view,
            "osub-open",
            "启用 OpenSubtitles 在线搜索",
            "已接入播放器「音字」抽屉的在线搜字幕与一键热加载",
            view.app_settings.online_sub_opensubtitles,
            |this, cx| {
                this.app_settings.online_sub_opensubtitles =
                    !this.app_settings.online_sub_opensubtitles;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
    ])
    .into_any_element()
}

/// 播放器 → 外部播放器
fn render_external_player_tab(
    view: &mut BeaverAppView,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    const PLAYER_OPTS: &[(&str, &str)] = &[
        ("builtin", "Beaver 内置播放器"),
        ("mpv", "外部 MPV"),
        ("potplayer", "PotPlayer"),
    ];
    let cur_p = PLAYER_OPTS
        .iter()
        .find(|(v, _)| *v == view.app_settings.external_player.as_str())
        .copied()
        .unwrap_or(("builtin", "Beaver 内置播放器"));

    let mpv_status = match detect_mpv_exe(&view.app_settings.external_mpv_path) {
        Some(p) => format!("已就绪：{}", p.display()),
        None => "未检测到 mpv.exe（可留空装入 PATH 或展开填写路径）".to_string(),
    };
    let pot_status = match detect_potplayer_exe(&view.app_settings.external_potplayer_path) {
        Some(p) => format!("已就绪：{}", p.display()),
        None => "未检测到 PotPlayer（可留空自动探测或展开填写路径）".to_string(),
    };

    settings_group_card(vec![
        settings_select_row(
            "ext-player",
            "默认播放器",
            "内置播放器享 Google TV 无边框界面与弹幕；外调支持进度回传与本地 Header 代理",
            cur_p.1,
            PLAYER_OPTS,
            cur_p.0,
            view,
            |this, val, cx| {
                this.app_settings.external_player = val.to_string();
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_disclosure_row(
            view,
            "ext-mpv-path",
            "外部 MPV 路径（含 Lua 进度回传）",
            mpv_status,
            view.expanded_setting_disclosure == Some("ext-mpv-path"),
            if view.expanded_setting_disclosure == Some("ext-mpv-path") {
                Some(
                    h_flex()
                        .w_full()
                        .gap_2p5()
                        .items_center()
                        .child(div().flex_1().child(Input::new(&view.ext_mpv_input)))
                        .child(
                            gtv_primary_pill_btn("save-ext-mpv", IconName::Check, "保存")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app_settings.external_mpv_path =
                                        this.ext_mpv_input.read(cx).value().to_string();
                                    this.save_app_settings(Some("外部 MPV 路径已保存"), cx);
                                })),
                        )
                        .into_any_element(),
                )
            } else {
                None
            },
            cx,
        ),
        settings_disclosure_row(
            view,
            "ext-pot-path",
            "PotPlayer 路径（含本地 Header 轻代理）",
            pot_status,
            view.expanded_setting_disclosure == Some("ext-pot-path"),
            if view.expanded_setting_disclosure == Some("ext-pot-path") {
                Some(
                    h_flex()
                        .w_full()
                        .gap_2p5()
                        .items_center()
                        .child(div().flex_1().child(Input::new(&view.ext_potplayer_input)))
                        .child(
                            gtv_primary_pill_btn("save-ext-pot", IconName::Check, "保存")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app_settings.external_potplayer_path =
                                        this.ext_potplayer_input.read(cx).value().to_string();
                                    this.save_app_settings(Some("PotPlayer 路径已保存"), cx);
                                })),
                        )
                        .into_any_element(),
                )
            } else {
                None
            },
            cx,
        ),
    ])
    .into_any_element()
}

/// 播放器 → 弹幕
fn render_danmaku_tab(view: &mut BeaverAppView, cx: &mut Context<BeaverAppView>) -> AnyElement {
    const AREA_OPTS: &[(&str, &str)] = &[("1/4 屏", "1/4 屏"), ("半屏", "半屏"), ("全屏", "全屏")];
    const OPACITY_OPTS: &[(u8, &str)] = &[(70, "70%"), (85, "85%"), (90, "90%"), (100, "100%")];

    let cur_area = AREA_OPTS
        .iter()
        .find(|(v, _)| *v == view.app_settings.danmaku_area.as_str())
        .map(|(v, _)| *v)
        .unwrap_or("半屏");
    let op_label = match view.app_settings.danmaku_opacity_pct {
        70 => "70%",
        85 => "85%",
        100 => "100%",
        _ => "90%",
    };

    settings_group_card(vec![
        settings_toggle_row(
            view,
            "dm-default-on",
            "默认开启弹幕",
            "播放时自动显示视频弹幕",
            view.app_settings.danmaku_enabled_default,
            |this, cx| {
                this.app_settings.danmaku_enabled_default =
                    !this.app_settings.danmaku_enabled_default;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_select_row(
            "dm-area",
            "默认显示区域",
            "避免弹幕遮挡底部字幕与关键画面",
            cur_area,
            AREA_OPTS,
            cur_area,
            view,
            |this, val, cx| {
                this.app_settings.danmaku_area = val.to_string();
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_select_row(
            "dm-opacity",
            "弹幕不透明度",
            "调节弹幕文字与描边的整体清晰度",
            op_label,
            OPACITY_OPTS,
            view.app_settings.danmaku_opacity_pct,
            view,
            |this, val, cx| {
                this.app_settings.danmaku_opacity_pct = val;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_disclosure_row(
            view,
            "dm-dandan-auth",
            "弹弹play 开放平台凭证",
            if view.app_settings.dandanplay_app_id.trim().is_empty() {
                "官方 v2 接口需填写 AppId / AppSecret（本地 DPAPI 加密）；留空也可仅使用自定义 danmu_api".to_string()
            } else {
                format!(
                    "已配置 AppId：{}（修改后点击保存并测试连接）",
                    view.app_settings.dandanplay_app_id.trim()
                )
            },
            view.expanded_setting_disclosure == Some("dm-dandan-auth"),
            if view.expanded_setting_disclosure == Some("dm-dandan-auth") {
                Some(
                    v_flex()
                        .w_full()
                        .gap_2()
                        .child(Input::new(&view.dandan_appid_input))
                        .child(Input::new(&view.dandan_secret_input).mask_toggle())
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .justify_end()
                                .child(
                                    gtv_secondary_pill_btn(
                                        "test-dandan-auth",
                                        IconName::RefreshCw,
                                        "测试连接",
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.test_dandanplay_credentials(cx);
                                    })),
                                )
                                .child(
                                    gtv_primary_pill_btn(
                                        "save-dandan-auth",
                                        IconName::Check,
                                        "保存凭证",
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.save_dandanplay_credentials(cx);
                                    })),
                                ),
                        )
                        .into_any_element(),
                )
            } else {
                None
            },
            cx,
        ),
        settings_disclosure_row(
            view,
            "dm-api-cfg",
            "自定义弹幕 API（danmu_api）",
            "优先从自建 danmu_api 拉取（无需弹弹play 凭证）；未命中时若已配置凭证会自动回退官方接口",
            view.expanded_setting_disclosure == Some("dm-api-cfg"),
            if view.expanded_setting_disclosure == Some("dm-api-cfg") {
                Some(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().child(Input::new(&view.danmu_api_input)))
                        .child(
                            gtv_secondary_pill_btn(
                                "test-danmu-api",
                                IconName::RefreshCw,
                                "测试连接",
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.test_custom_danmu_api(cx);
                            })),
                        )
                        .child(
                            gtv_primary_pill_btn("save-danmu-api", IconName::Check, "保存")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app_settings.custom_danmu_api_url =
                                        this.danmu_api_input.read(cx).value().to_string();
                                    this.save_app_settings(Some("自定义弹幕 API 已保存"), cx);
                                })),
                        )
                        .into_any_element(),
                )
            } else {
                None
            },
            cx,
        ),
        settings_disclosure_row(
            view,
            "dm-block-cfg",
            "屏蔽关键词 / 正则表达式",
            "支持多个关键词或正则，使用逗号或换行分隔",
            view.expanded_setting_disclosure == Some("dm-block-cfg"),
            if view.expanded_setting_disclosure == Some("dm-block-cfg") {
                Some(
                    h_flex()
                        .w_full()
                        .gap_2p5()
                        .items_center()
                        .child(div().flex_1().child(Input::new(&view.danmaku_block_input)))
                        .child(
                            gtv_primary_pill_btn("save-dm-block", IconName::Check, "保存规则")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app_settings.danmaku_block_keywords =
                                        this.danmaku_block_input.read(cx).value().to_string();
                                    this.save_app_settings(Some("弹幕屏蔽规则已保存"), cx);
                                })),
                        )
                        .into_any_element(),
                )
            } else {
                None
            },
            cx,
        ),
        settings_toggle_row(
            view,
            "dm-block-top",
            "屏蔽顶部固定弹幕",
            "过滤所有顶部居中的固定弹幕",
            view.app_settings.danmaku_block_top,
            |this, cx| {
                this.app_settings.danmaku_block_top = !this.app_settings.danmaku_block_top;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_toggle_row(
            view,
            "dm-block-bottom",
            "屏蔽底部固定弹幕",
            "过滤所有底部居中可能遮挡字幕的固定弹幕",
            view.app_settings.danmaku_block_bottom,
            |this, cx| {
                this.app_settings.danmaku_block_bottom = !this.app_settings.danmaku_block_bottom;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
        settings_toggle_row(
            view,
            "dm-block-color",
            "屏蔽彩色弹幕",
            "仅保留纯白色弹幕，减少画面视觉干扰",
            view.app_settings.danmaku_block_color,
            |this, cx| {
                this.app_settings.danmaku_block_color = !this.app_settings.danmaku_block_color;
                this.save_app_settings(None, cx);
            },
            cx,
        ),
    ])
    .into_any_element()
}

/// 缓存内嵌品牌 Logo 位图（整个进程生命周期只解码一次）
fn brand_logo_image() -> Arc<Image> {
    static LOGO: OnceLock<Arc<Image>> = OnceLock::new();
    Arc::clone(LOGO.get_or_init(|| {
        let bytes = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/icons/beaver-brand.png"
        ));
        Arc::new(Image::from_bytes(ImageFormat::Png, bytes.to_vec()))
    }))
}

/// 关于 → Beaver
fn render_about_tab(view: &mut BeaverAppView, cx: &mut Context<BeaverAppView>) -> AnyElement {
    let diag_row = h_flex()
        .w_full()
        .px(px(24.))
        .py(px(18.))
        .gap_6()
        .items_center()
        .justify_between()
        .child(row_text_block(
            "导出诊断日志",
            "打包本地运行日志用于反馈问题（已自动去除账号与密码信息）",
        ))
        .child(
            gtv_secondary_pill_btn("about-diag", IconName::RefreshCw, "导出日志").on_click(
                cx.listener(|this, _, _, cx| {
                    this.export_crash_diagnostic_bundle(cx);
                }),
            ),
        )
        .into_any_element();

    let update_row = h_flex()
        .w_full()
        .px(px(24.))
        .py(px(18.))
        .gap_6()
        .items_center()
        .justify_between()
        .child(row_text_block(
            "检查更新",
            view.update_status_msg
                .clone()
                .unwrap_or_else(|| "检查是否有可用新版本".to_string()),
        ))
        .child(
            gtv_primary_pill_btn("about-update", IconName::RefreshCw, "检查更新").on_click(
                cx.listener(|this, _, _, cx| {
                    this.check_for_updates_now(cx);
                }),
            ),
        )
        .into_any_element();

    let brand_card = div()
        .w_full()
        .rounded(px(16.))
        .bg(rgba(0x0E10_1CFF))
        .border_1()
        .border_color(rgba(0xFFFF_FF14))
        .py(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .child(
            img(brand_logo_image())
                .h(px(180.))
                .object_fit(ObjectFit::Contain),
        );

    v_flex()
        .w_full()
        .gap_5()
        .child(brand_card)
        .child(settings_group_card(vec![
            settings_info_row("软件名称", "简洁流畅的桌面端影院播放器", "Beaver".into()),
            settings_info_row("当前版本", "", concat!("v", env!("CARGO_PKG_VERSION")).into()),
            settings_info_row("开源许可", "基于 libmpv 播放内核，支持自由替换动态库", "LGPL v2.1+".into()),
        ]))
        .child(settings_group_card(vec![diag_row, update_row]))
        .into_any_element()
}
