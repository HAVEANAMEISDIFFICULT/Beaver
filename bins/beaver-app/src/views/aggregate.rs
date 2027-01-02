use std::time::Instant;

use beaver_core::{MediaItem, MediaKind, MediaLibrary, ServerListSort, SeriesClickAction};
use beaver_ui_kit::{
    CANVAS_BG_RGBA, GTV_SURFACE_RGBA, GTV_TEXT_PRIMARY_RGBA, GTV_TEXT_SECONDARY_RGBA,
    cinematic_loading_view, default_backdrop_placeholder, empty_state_card, favorite_episode_card,
    floating_circle_btn, gtv_primary_pill_btn, poster_card, provider_logo_image,
    resume_backdrop_card, shimmer_light_overlay,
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
use crate::motion::ScrollAxis;

/// 聚合页三栏视图分类
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AggregateTab {
    #[default]
    Resume,
    Favorites,
    Libraries,
}

impl AggregateTab {
    pub const ALL: &'static [Self] = &[Self::Resume, Self::Favorites, Self::Libraries];

    pub fn label(self) -> &'static str {
        match self {
            Self::Resume => "继续播放",
            Self::Favorites => "收藏",
            Self::Libraries => "媒体库",
        }
    }
}

/// 渲染按服务器分组的「聚合」页面（继续播放 / 收藏 / 媒体库）
pub fn render_aggregate(
    view: &mut BeaverAppView,
    window: &mut Window,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    if view.servers.is_empty() {
        return v_flex()
            .size_full()
            .bg(rgba(CANVAS_BG_RGBA))
            .pt(px(96.))
            .px(px(44.))
            .child(
                empty_state_card(
                    "尚未连接媒体服务器",
                    "添加 Emby / Jellyfin / 飞牛影视服务器后即可在此跨服聚合浏览。",
                )
                .child(
                    div().pt_3().child(
                        gtv_primary_pill_btn("agg-add-srv", IconName::Server, "添加媒体服务器")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_add_server_modal(window, cx);
                            })),
                    ),
                ),
            )
            .into_any_element();
    }

    if view.aggregate_loading && view.aggregate_feed.servers.is_empty() {
        return cinematic_loading_view(0x4C6E_F528, view.current_spin_phase()).into_any_element();
    }

    let now = Instant::now();
    let shimmer_phase = view.current_shimmer_phase();
    let active_tab = view.aggregate_tab;
    let show_private = view.app_settings.server_show_private;
    let cur_sort = view.app_settings.server_list_sort;
    let play_series_on_click =
        view.app_settings.series_click_action == SeriesClickAction::Play;

    let page_handle = view.scroll_handle_for("page:aggregate");
    let page_wheel_handle = page_handle.clone();
    let vh = f32::from(window.viewport_size().height).max(600.0);
    let raw_scroll_y = (-f32::from(page_handle.offset().y)).max(0.0);
    let vis_top = raw_scroll_y - 520.0;
    let vis_bottom = raw_scroll_y + vh + 640.0;

    // 零拷贝：通过索引列表筛选和排序可见服务器，避免每帧深拷贝聚合数据
    let agg_feed = std::sync::Arc::clone(&view.aggregate_feed);
    let mut visible_indices: Vec<usize> = agg_feed
        .servers
        .iter()
        .enumerate()
        .filter(|(_, g)| {
            let is_private = view.app_settings.extra_for_server(&g.server_id).is_private;
            (show_private || !is_private)
                && !view.aggregate_hidden_servers.contains(&g.server_id)
        })
        .map(|(idx, _)| idx)
        .collect();

    visible_indices.sort_by(|&ia, &ib| {
        let a = &agg_feed.servers[ia];
        let b = &agg_feed.servers[ib];
        match cur_sort {
            ServerListSort::Default => {
                let oa = view
                    .servers
                    .iter()
                    .find(|s| s.id == a.server_id)
                    .map(|s| s.sort_order)
                    .unwrap_or(i32::MAX);
                let ob = view
                    .servers
                    .iter()
                    .find(|s| s.id == b.server_id)
                    .map(|s| s.sort_order)
                    .unwrap_or(i32::MAX);
                oa.cmp(&ob)
            }
            ServerListSort::Name => a
                .server_name
                .to_lowercase()
                .cmp(&b.server_name.to_lowercase()),
            ServerListSort::LastWatched => {
                let ta = view
                    .server_last_watched
                    .get(&a.server_id)
                    .map(String::as_str)
                    .unwrap_or("");
                let tb = view
                    .server_last_watched
                    .get(&b.server_id)
                    .map(String::as_str)
                    .unwrap_or("");
                tb.cmp(ta).then_with(|| a.server_name.cmp(&b.server_name))
            }
        }
    });

    // 顶部控制栏：左侧三栏胶囊切换 + 右侧「显示与排序」按钮
    let mut tab_bar = h_flex()
        .p(px(4.))
        .gap(px(2.))
        .rounded_full()
        .bg(rgba(0x1C1F_26E0))
        .border_1()
        .border_color(rgba(0xFFFF_FF18))
        .items_center();
    for &tab in AggregateTab::ALL {
        let is_active = active_tab == tab;
        tab_bar = tab_bar.child(
            div()
                .id(ElementId::Name(format!("agg-tab-{tab:?}").into()))
                .h(px(34.))
                .px(px(20.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_sm()
                .font_weight(if is_active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if is_active {
                    rgba(GTV_TEXT_PRIMARY_RGBA)
                } else {
                    rgba(0xC5CA_D3D8)
                })
                .bg(if is_active {
                    rgba(0xFFFF_FF28)
                } else {
                    rgba(0x0000_0000)
                })
                .hover(|s| {
                    if is_active {
                        s.bg(rgba(0xFFFF_FF30))
                    } else {
                        s.bg(rgba(0xFFFF_FF12))
                            .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                    }
                })
                .child(tab.label())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.aggregate_tab != tab {
                        this.aggregate_tab = tab;
                        this.smooth_scroll.cancel("page:aggregate");
                        this.scroll_handle_for("page:aggregate")
                            .set_offset(point(px(0.), px(0.)));
                        cx.notify();
                    }
                })),
        );
    }

    let sort_open = view.aggregate_sort_open;
    let sort_btn = h_flex()
        .id("agg-sort-btn")
        .h(px(40.))
        .px_4()
        .gap_2()
        .rounded_full()
        .items_center()
        .cursor_pointer()
        .border_1()
        .border_color(if sort_open {
            rgba(0xFFFF_FF48)
        } else {
            rgba(0xFFFF_FF1E)
        })
        .bg(if sort_open {
            rgba(0x2B2F_38F0)
        } else {
            rgba(0x1C1F_26E0)
        })
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
        .hover(|s| s.bg(rgba(0x2A2E_37F0)).border_color(rgba(0xFFFF_FF36)))
        .child(IconName::ArrowUpDown)
        .child("显示与排序")
        .on_click(cx.listener(|this, _, _, cx| {
            cx.stop_propagation();
            let just_closed = this
                .aggregate_sort_closed_at
                .is_some_and(|t| t.elapsed().as_millis() < 80);
            if this.aggregate_sort_open || just_closed {
                this.aggregate_sort_open = false;
                this.aggregate_sort_closed_at = None;
                this.dropdown_motion.clear("agg:sort");
            } else {
                this.aggregate_sort_open = true;
                this.dropdown_motion.trigger("agg:sort", Instant::now());
            }
            cx.notify();
        }));

    let mut content = v_flex()
        .w_full()
        .min_w_0()
        .pt(px(80.))
        .pb(px(48.))
        .gap_6()
        .child(
            h_flex()
                .w_full()
                .px(px(40.))
                .items_center()
                .justify_between()
                .gap_3()
                .child(tab_bar)
                .child(sort_btn),
        );

    for warn in &agg_feed.warnings {
        content = content.child(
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

    // 纵向视口虚拟化固定行高常量（顶部控制栏 80+40=120，gap 24）
    const SEC_GAP: f32 = 24.0;
    const AGG_RESUME_SEC_H: f32 = 272.0;
    const AGG_LIB_SEC_H: f32 = 238.0;
    const AGG_FAV_HDR_H: f32 = 34.0;
    const AGG_FAV_SUBROW_H: f32 = 328.0;
    const AGG_FAV_INNER_GAP: f32 = 12.0;
    let warnings_h = if agg_feed.warnings.is_empty() {
        0.0
    } else {
        agg_feed.warnings.len() as f32 * (38.0 + SEC_GAP)
    };
    let mut cursor_y = 120.0 + SEC_GAP + warnings_h;

    // 三栏内容区
    let mut sections_count = 0usize;
    match active_tab {
        AggregateTab::Resume => {
            for &gi in &visible_indices {
                let group = &agg_feed.servers[gi];
                if group.resume_items.is_empty() {
                    continue;
                }
                sections_count += 1;
                let sec_top = cursor_y;
                let sec_bottom = sec_top + AGG_RESUME_SEC_H;
                cursor_y = sec_bottom + SEC_GAP;
                if sec_bottom < vis_top || sec_top > vis_bottom {
                    content = content.child(div().w_full().h(px(AGG_RESUME_SEC_H)).flex_shrink_0());
                    continue;
                }
                let row_key = format!("agg:resume:{}", group.server_id);
                let row_handle = view.scroll_handle_for(&row_key);
                let row_el = render_resume_hrow(
                    view,
                    &row_key,
                    &row_handle,
                    &group.resume_items,
                    shimmer_phase,
                    play_series_on_click,
                    cx,
                );
                content = content.child(
                    v_flex()
                        .w_full()
                        .h(px(AGG_RESUME_SEC_H))
                        .min_w_0()
                        .flex_shrink_0()
                        .gap_2p5()
                        .child(
                            div().w_full().px(px(40.)).flex().items_center().child(
                                server_jump_header(
                                    &group.server_id,
                                    &group.server_name,
                                    group.provider_kind,
                                    cx,
                                ),
                            ),
                        )
                        .child(row_el),
                );
            }
            if sections_count == 0 {
                content = content.child(
                    div().w_full().px(px(40.)).child(empty_state_card(
                        "暂无继续播放记录",
                        "在任意服务器观看影片后，进度会按服务器汇总显示在这里。",
                    )),
                );
            }
        }
        AggregateTab::Favorites => {
            for &gi in &visible_indices {
                let group = &agg_feed.servers[gi];
                if group.favorite_items.is_empty() {
                    continue;
                }
                sections_count += 1;
                let movies: Vec<&MediaItem> = group
                    .favorite_items
                    .iter()
                    .filter(|i| i.kind == MediaKind::Movie)
                    .collect();
                let series: Vec<&MediaItem> = group
                    .favorite_items
                    .iter()
                    .filter(|i| i.kind == MediaKind::Series)
                    .collect();
                let episodes: Vec<&MediaItem> = group
                    .favorite_items
                    .iter()
                    .filter(|i| i.kind == MediaKind::Episode)
                    .collect();
                let others: Vec<&MediaItem> = group
                    .favorite_items
                    .iter()
                    .filter(|i| {
                        !matches!(i.kind, MediaKind::Movie | MediaKind::Series | MediaKind::Episode)
                    })
                    .collect();

                let mut sub_y = cursor_y + AGG_FAV_HDR_H;
                let mut srv_block = v_flex().w_full().min_w_0().flex_shrink_0().gap_3().child(
                    div()
                        .w_full()
                        .h(px(AGG_FAV_HDR_H))
                        .px(px(40.))
                        .flex()
                        .items_center()
                        .child(server_jump_header(
                            &group.server_id,
                            &group.server_name,
                            group.provider_kind,
                            cx,
                        )),
                );
                let sub_groups: [(&'static str, &str, &[&MediaItem], bool); 4] = [
                    ("收藏的电影", "movie", &movies, false),
                    ("收藏的剧", "series", &series, false),
                    ("收藏的集", "episode", &episodes, true),
                    ("其他收藏", "other", &others, false),
                ];
                for (label, slug, list, is_ep) in sub_groups {
                    if list.is_empty() {
                        continue;
                    }
                    let row_h = if is_ep { 256.0 } else { AGG_FAV_SUBROW_H };
                    let r_top = sub_y + AGG_FAV_INNER_GAP;
                    let r_bottom = r_top + row_h;
                    sub_y = r_bottom;
                    if r_bottom < vis_top || r_top > vis_bottom {
                        srv_block = srv_block.child(div().w_full().h(px(row_h)).flex_shrink_0());
                    } else {
                        let row_key = format!("agg:fav:{slug}:{}", group.server_id);
                        let row_handle = view.scroll_handle_for(&row_key);
                        let row_el = if is_ep {
                            render_fav_episode_hrow(
                                view,
                                &row_key,
                                &row_handle,
                                list,
                                shimmer_phase,
                                cx,
                            )
                        } else {
                            render_poster_hrow(
                                view,
                                &row_key,
                                &row_handle,
                                list,
                                shimmer_phase,
                                cx,
                            )
                        };
                        srv_block = srv_block.child(
                            v_flex()
                                .w_full()
                                .h(px(row_h))
                                .min_w_0()
                                .flex_shrink_0()
                                .gap_1p5()
                                .child(sub_group_label(label))
                                .child(row_el),
                        );
                    }
                }
                let block_h = sub_y - cursor_y;
                cursor_y += block_h + SEC_GAP;
                content = content.child(srv_block);
            }
            if sections_count == 0 {
                content = content.child(
                    div().w_full().px(px(40.)).child(empty_state_card(
                        "暂无收藏影片",
                        "在影片详情页点击收藏后，会按服务器及电影/剧集分类展示在这里。",
                    )),
                );
            }
        }
        AggregateTab::Libraries => {
            for &gi in &visible_indices {
                let group = &agg_feed.servers[gi];
                if group.libraries.is_empty() {
                    continue;
                }
                sections_count += 1;
                let sec_top = cursor_y;
                let sec_bottom = sec_top + AGG_LIB_SEC_H;
                cursor_y = sec_bottom + SEC_GAP;
                if sec_bottom < vis_top || sec_top > vis_bottom {
                    content = content.child(div().w_full().h(px(AGG_LIB_SEC_H)).flex_shrink_0());
                    continue;
                }
                let row_key = format!("agg:libs:{}", group.server_id);
                let row_handle = view.scroll_handle_for(&row_key);
                let row_el = render_library_hrow(
                    view,
                    &row_key,
                    &row_handle,
                    &group.libraries,
                    shimmer_phase,
                    cx,
                );
                content = content.child(
                    v_flex()
                        .w_full()
                        .h(px(AGG_LIB_SEC_H))
                        .min_w_0()
                        .flex_shrink_0()
                        .gap_2p5()
                        .child(
                            div().w_full().px(px(40.)).flex().items_center().child(
                                server_jump_header(
                                    &group.server_id,
                                    &group.server_name,
                                    group.provider_kind,
                                    cx,
                                ),
                            ),
                        )
                        .child(row_el),
                );
            }
            if sections_count == 0 {
                content = content.child(
                    div().w_full().px(px(40.)).child(empty_state_card(
                        "暂无可显示的媒体库",
                        "请在右上角「显示与排序」中检查是否隐藏了对应服务器。",
                    )),
                );
            }
        }
    }

    // 右上角「显示与排序」浮层（挂在滚动容器外层避免被裁剪）
    let sort_popover = if sort_open {
        let anim = view.dropdown_motion.sample("agg:sort", now);
        let top_px = anim
            .map(|(p, _)| 128.0 - 10.0 * (1.0 - p))
            .unwrap_or(128.0);
        let enabled_servers: Vec<_> = view
            .servers
            .iter()
            .filter(|s| s.enabled)
            .cloned()
            .collect();
        let est_h = (220.0 + enabled_servers.len() as f32 * 36.0).clamp(220.0, 480.0);

        let mut pop = v_flex()
            .id("agg-sort-popover")
            .absolute()
            .top(px(top_px))
            .right(px(40.))
            .w(px(252.))
            .p(px(8.))
            .gap_0p5()
            .rounded(px(16.))
            .overflow_hidden()
            .bg(rgba(0x2326_2CFA))
            .border_1()
            .border_color(rgba(0xFFFF_FF22))
            .shadow_lg()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.aggregate_sort_open {
                    this.aggregate_sort_open = false;
                    this.aggregate_sort_closed_at = Some(Instant::now());
                    this.dropdown_motion.clear("agg:sort");
                    cx.notify();
                }
            }))
            .child(pop_section_title("服务器排序"));

        for &s in ServerListSort::ALL {
            let active = cur_sort == s;
            pop = pop.child(
                pop_check_item(
                    ElementId::Name(format!("agg-sort-{s:?}").into()),
                    s.display_name(),
                    active,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.app_settings.server_list_sort = s;
                    this.save_app_settings(None, cx);
                })),
            );
        }

        pop = pop
            .child(pop_divider())
            .child(pop_section_title("显示选项"))
            .child(
                pop_check_item("agg-show-priv", "显示私密服务器", show_private).on_click(
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.app_settings.server_show_private =
                            !this.app_settings.server_show_private;
                        this.save_app_settings(None, cx);
                    }),
                ),
            );

        if !enabled_servers.is_empty() {
            pop = pop.child(pop_divider()).child(pop_section_title("显示服务器"));
            for srv in enabled_servers {
                let sid = srv.id.clone();
                let visible = !view.aggregate_hidden_servers.contains(&srv.id);
                pop = pop.child(
                    h_flex()
                        .id(ElementId::Name(format!("agg-vis-{}", srv.id).into()))
                        .w_full()
                        .h(px(34.))
                        .px_2p5()
                        .gap_2()
                        .rounded_lg()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .text_xs()
                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                        .hover(|s| s.bg(rgba(0xFFFF_FF14)))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_2()
                                .items_center()
                                .child(
                                    img(provider_logo_image(Some(srv.kind)))
                                        .w(px(18.))
                                        .h(px(18.))
                                        .rounded(px(4.))
                                        .flex_shrink_0()
                                        .object_fit(ObjectFit::Contain),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(srv.name.clone()),
                                ),
                        )
                        .when(visible, |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                                    .child(IconName::Check),
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if !this.aggregate_hidden_servers.remove(&sid) {
                                this.aggregate_hidden_servers.insert(sid.clone());
                            }
                            cx.notify();
                        })),
                );
            }
        }

        if let Some((p, alpha)) = anim {
            pop = pop
                .max_h(px((est_h * (0.14 + 0.86 * p)).max(28.0)))
                .opacity(alpha);
        }
        Some(pop.into_any_element())
    } else {
        None
    };

    let scroll_el = div()
        .id("aggregate-scroll")
        .size_full()
        .min_w_0()
        .overflow_y_scroll()
        .overflow_x_hidden()
        .track_scroll(&page_handle)
        .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, cx| {
            match ev.delta {
                ScrollDelta::Lines(lines) => {
                    if lines.y.abs() > 0.001 {
                        let px_dy = f32::from(ev.delta.pixel_delta(window.line_height()).y);
                        this.smooth_scroll.add_delta(
                            "page:aggregate",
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
                    this.smooth_scroll.cancel("page:aggregate");
                    cx.notify();
                }
            }
        }))
        .child(content);

    div()
        .relative()
        .size_full()
        .bg(rgba(CANVAS_BG_RGBA))
        .child(scroll_el)
        .child(
            Scrollbar::vertical(&page_handle)
                .id("sb-aggregate-page")
                .mode(ScrollbarMode::Hover),
        )
        .children(sort_popover)
        .into_any_element()
}

/// 可点击跳转至对应服务器首页的标题行（官方 Logo + 粗体名称 + 右箭头）
fn server_jump_header(
    server_id: &str,
    server_name: &str,
    kind: beaver_core::ProviderKind,
    cx: &mut Context<BeaverAppView>,
) -> Stateful<Div> {
    let sid_jump = server_id.to_string();
    h_flex()
        .id(ElementId::Name(format!("agg-srv-hdr-{server_id}").into()))
        .gap_2()
        .py_1()
        .pr_2()
        .rounded_lg()
        .items_center()
        .self_start()
        .cursor_pointer()
        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
        .hover(|s| s.opacity(0.82))
        .child(
            img(provider_logo_image(Some(kind)))
                .w(px(24.))
                .h(px(24.))
                .rounded(px(6.))
                .flex_shrink_0()
                .object_fit(ObjectFit::Contain),
        )
        .child(
            div()
                .text_xl()
                .font_weight(FontWeight::BOLD)
                .child(server_name.to_string()),
        )
        .child(
            div()
                .text_sm()
                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                .child(IconName::ChevronRight),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.jump_to_server_home(sid_jump.clone(), cx);
        }))
}

fn sub_group_label(text: &'static str) -> Div {
    div()
        .px(px(40.))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
        .child(text)
}

fn pop_section_title(text: &'static str) -> Div {
    div()
        .px_2p5()
        .pt_1p5()
        .pb_1()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
        .child(text)
}

fn pop_divider() -> Div {
    div().w_full().h(px(1.)).my_1().bg(rgba(0xFFFF_FF14))
}

fn pop_check_item(id: impl Into<ElementId>, label: &'static str, checked: bool) -> Stateful<Div> {
    h_flex()
        .id(id)
        .w_full()
        .h(px(34.))
        .px_2p5()
        .rounded_lg()
        .items_center()
        .justify_between()
        .cursor_pointer()
        .text_xs()
        .font_weight(if checked {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        })
        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
        .hover(|s| s.bg(rgba(0xFFFF_FF14)))
        .child(label)
        .when(checked, |d| d.child(IconName::Check))
}

fn render_resume_hrow(
    view: &BeaverAppView,
    row_key: &str,
    row_handle: &ScrollHandle,
    items: &[MediaItem],
    shimmer_phase: f32,
    play_series_on_click: bool,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    let rk_wheel = row_key.to_string();
    let rk_left = row_key.to_string();
    let rk_right = row_key.to_string();
    let wheel_h = row_handle.clone();
    let left_h = row_handle.clone();
    let right_h = row_handle.clone();
    let cur_x = f32::from(row_handle.offset().x);
    let max_x = f32::from(row_handle.max_offset().x).max(0.0);

    let mut inner = h_flex()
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
                            &rk_wheel,
                            &wheel_h,
                            ScrollAxis::Horizontal,
                            px_dx * 2.4,
                            11.5,
                        );
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
                ScrollDelta::Pixels(_) => {
                    this.smooth_scroll.cancel(&rk_wheel);
                }
            }
        }));

    for (i, item) in items.iter().enumerate() {
        let img_url = item
            .backdrop_url
            .as_deref()
            .or_else(|| item.episode_still_url())
            .or(item.poster_url.as_deref());
        let (img_path, _) = view.services.fetch_image(img_url, &item.server_id, false);
        let shimmer = if img_path.is_none() && view.services.is_image_loading(img_url) {
            Some(shimmer_phase)
        } else {
            None
        };
        let item_c = (*item).clone();
        inner = inner.child(
            resume_backdrop_card(
                ElementId::Name(format!("{row_key}-{i}-{}", item.id).into()),
                item,
                img_path,
                shimmer,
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

    wrap_hrow_with_arrows(
        row_key,
        row_handle,
        inner,
        cur_x,
        max_x,
        items.len() >= 3,
        rk_left,
        left_h,
        rk_right,
        right_h,
        74.0,
        cx,
    )
}

fn render_poster_hrow(
    view: &BeaverAppView,
    row_key: &str,
    row_handle: &ScrollHandle,
    items: &[&MediaItem],
    shimmer_phase: f32,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    let rk_wheel = row_key.to_string();
    let rk_left = row_key.to_string();
    let rk_right = row_key.to_string();
    let wheel_h = row_handle.clone();
    let left_h = row_handle.clone();
    let right_h = row_handle.clone();
    let cur_x = f32::from(row_handle.offset().x);
    let max_x = f32::from(row_handle.max_offset().x).max(0.0);

    let mut inner = h_flex()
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
                            &rk_wheel,
                            &wheel_h,
                            ScrollAxis::Horizontal,
                            px_dx * 2.4,
                            11.5,
                        );
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
                ScrollDelta::Pixels(_) => {
                    this.smooth_scroll.cancel(&rk_wheel);
                }
            }
        }));

    for (i, item) in items.iter().enumerate() {
        let (poster_path, _) =
            view.services
                .fetch_image(item.poster_url.as_deref(), &item.server_id, false);
        let shimmer = if poster_path.is_none()
            && view.services.is_image_loading(item.poster_url.as_deref())
        {
            Some(shimmer_phase)
        } else {
            None
        };
        let item_c = (*item).clone();
        inner = inner.child(
            poster_card(
                ElementId::Name(format!("{row_key}-{i}-{}", item.id).into()),
                item,
                poster_path,
                shimmer,
                160.0,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_detail(item_c.clone(), cx);
            })),
        );
    }

    wrap_hrow_with_arrows(
        row_key,
        row_handle,
        inner,
        cur_x,
        max_x,
        items.len() >= 5,
        rk_left,
        left_h,
        rk_right,
        right_h,
        106.0,
        cx,
    )
}

fn render_fav_episode_hrow(
    view: &BeaverAppView,
    row_key: &str,
    row_handle: &ScrollHandle,
    items: &[&MediaItem],
    shimmer_phase: f32,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    let rk_wheel = row_key.to_string();
    let rk_left = row_key.to_string();
    let rk_right = row_key.to_string();
    let wheel_h = row_handle.clone();
    let left_h = row_handle.clone();
    let right_h = row_handle.clone();
    let cur_x = f32::from(row_handle.offset().x);
    let max_x = f32::from(row_handle.max_offset().x).max(0.0);

    let mut inner = h_flex()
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
                            &rk_wheel,
                            &wheel_h,
                            ScrollAxis::Horizontal,
                            px_dx * 2.4,
                            11.5,
                        );
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
                ScrollDelta::Pixels(_) => {
                    this.smooth_scroll.cancel(&rk_wheel);
                }
            }
        }));

    for (i, item) in items.iter().enumerate() {
        let img_url = item
            .episode_still_url()
            .or(item.backdrop_url.as_deref())
            .or(item.poster_url.as_deref());
        let (img_path, _) = view.services.fetch_image(img_url, &item.server_id, false);
        let shimmer = if img_path.is_none() && view.services.is_image_loading(img_url) {
            Some(shimmer_phase)
        } else {
            None
        };
        let item_c = (*item).clone();
        inner = inner.child(
            favorite_episode_card(
                ElementId::Name(format!("{row_key}-{i}-{}", item.id).into()),
                item,
                img_path,
                shimmer,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_detail(item_c.clone(), cx);
            })),
        );
    }

    wrap_hrow_with_arrows(
        row_key,
        row_handle,
        inner,
        cur_x,
        max_x,
        items.len() >= 3,
        rk_left,
        left_h,
        rk_right,
        right_h,
        70.0,
        cx,
    )
}

fn render_library_hrow(
    view: &BeaverAppView,
    row_key: &str,
    row_handle: &ScrollHandle,
    libs: &[MediaLibrary],
    shimmer_phase: f32,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    let rk_wheel = row_key.to_string();
    let rk_left = row_key.to_string();
    let rk_right = row_key.to_string();
    let wheel_h = row_handle.clone();
    let left_h = row_handle.clone();
    let right_h = row_handle.clone();
    let cur_x = f32::from(row_handle.offset().x);
    let max_x = f32::from(row_handle.max_offset().x).max(0.0);

    let mut inner = h_flex()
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
                            &rk_wheel,
                            &wheel_h,
                            ScrollAxis::Horizontal,
                            px_dx * 2.4,
                            11.5,
                        );
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
                ScrollDelta::Pixels(_) => {
                    this.smooth_scroll.cancel(&rk_wheel);
                }
            }
        }));

    for (i, lib) in libs.iter().enumerate() {
        let (img_path, _) =
            view.services
                .fetch_image(lib.poster_url.as_deref(), &lib.server_id, false);
        let shimmer = if img_path.is_none()
            && view.services.is_image_loading(lib.poster_url.as_deref())
        {
            Some(shimmer_phase)
        } else {
            None
        };
        let cover = if let Some(path) = img_path {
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
                img(default_backdrop_placeholder())
                    .size_full()
                    .rounded(px(13.))
                    .object_fit(ObjectFit::Cover),
            );
            if let Some(phase) = shimmer {
                ph = ph.child(shimmer_light_overlay(phase));
            }
            ph.into_any_element()
        };

        let srv_id = lib.server_id.clone();
        let lib_id = lib.id.clone();
        let lib_name = lib.name.clone();
        inner = inner.child(
            div()
                .id(ElementId::Name(format!("{row_key}-{i}-{}", lib.id).into()))
                .w(px(260.))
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
                        .w(px(256.))
                        .h(px(144.))
                        .rounded(px(14.))
                        .overflow_hidden()
                        .bg(rgba(GTV_SURFACE_RGBA))
                        .border_2()
                        .border_color(rgba(0xFFFF_FF14))
                        .hover(|s| s.border_color(rgba(0xF1F3_F4FF)))
                        .child(cover),
                )
                .child(
                    div()
                        .w_full()
                        .px(px(2.))
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(lib.name.clone()),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected_server_id = Some(srv_id.clone());
                    this.open_library(srv_id.clone(), lib_id.clone(), lib_name.clone(), cx);
                })),
        );
    }

    wrap_hrow_with_arrows(
        row_key,
        row_handle,
        inner,
        cur_x,
        max_x,
        libs.len() >= 4,
        rk_left,
        left_h,
        rk_right,
        right_h,
        66.0,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn wrap_hrow_with_arrows(
    row_key: &str,
    row_handle: &ScrollHandle,
    inner: Div,
    cur_x: f32,
    max_x: f32,
    show_arrows_fallback: bool,
    rk_left: String,
    left_h: ScrollHandle,
    rk_right: String,
    right_h: ScrollHandle,
    arrow_top_px: f32,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    let scroller = div()
        .id(ElementId::Name(format!("hscroll-{row_key}").into()))
        .flex()
        .flex_row()
        .items_start()
        .w_full()
        .min_w_0()
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .track_scroll(row_handle)
        .pt(px(2.))
        .pb(px(4.))
        .child(inner);

    let show_arrows = max_x > 2.0 || show_arrows_fallback;
    let at_left = cur_x >= -1.0;
    let at_right = max_x > 2.0 && cur_x <= -(max_x - 1.0);

    div()
        .relative()
        .w_full()
        .min_w_0()
        .child(scroller)
        .when(show_arrows && !at_left, |d| {
            d.child(
                floating_circle_btn(
                    ElementId::Name(format!("larr-{row_key}").into()),
                    32.0,
                )
                .absolute()
                .left(px(14.))
                .top(px(arrow_top_px))
                .child(IconName::ChevronLeft)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.smooth_scroll.add_delta(
                        &rk_left,
                        &left_h,
                        ScrollAxis::Horizontal,
                        600.0,
                        11.5,
                    );
                    cx.notify();
                })),
            )
        })
        .when(show_arrows && !at_right, |d| {
            d.child(
                floating_circle_btn(
                    ElementId::Name(format!("rarr-{row_key}").into()),
                    32.0,
                )
                .absolute()
                .right(px(14.))
                .top(px(arrow_top_px))
                .child(IconName::ChevronRight)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.smooth_scroll.add_delta(
                        &rk_right,
                        &right_h,
                        ScrollAxis::Horizontal,
                        -600.0,
                        11.5,
                    );
                    cx.notify();
                })),
            )
        })
        .into_any_element()
}
