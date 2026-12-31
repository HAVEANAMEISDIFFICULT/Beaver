use beaver_core::{CastAvatarStyle, MediaItem, MediaKind};
use beaver_ui_kit::{
    CANVAS_BG_RGBA, GTV_PILL_WHITE_RGBA, GTV_TEXT_PRIMARY_RGBA, GTV_TEXT_SECONDARY_RGBA,
    chip_button, default_avatar_placeholder, empty_state_card, gtv_primary_pill_btn,
    loading_ring_spinner, poster_card, section_header, shimmer_light_overlay,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    h_flex,
    input::Input,
    scroll::{Scrollbar, ScrollbarMode},
    v_flex,
};
use gpui_kit::*;

use crate::app_ui::BeaverAppView;
use crate::motion::ScrollAxis;

fn render_person_card(
    view: &BeaverAppView,
    id: ElementId,
    item: &MediaItem,
    cx: &mut Context<BeaverAppView>,
) -> impl IntoElement {
    let is_circle = view.app_settings.cast_avatar_style == CastAvatarStyle::Circle;
    let avatar_path =
        view.services
            .fetch_cast_avatar(item.poster_url.as_deref(), &item.server_id, is_circle);
    let avatar_loading =
        avatar_path.is_none() && view.services.is_avatar_loading(item.poster_url.as_deref(), is_circle);
    let shimmer_phase = view.current_shimmer_phase();

    let cast_avatar = if is_circle {
        let inner = if let Some(path) = avatar_path {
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
            .w(px(76.))
            .h(px(76.))
            .rounded_full()
            .overflow_hidden()
            .bg(rgba(0x0000_0000))
            .border_2()
            .border_color(rgba(0xFFFF_FF1A))
            .hover(|s| s.border_color(rgba(GTV_PILL_WHITE_RGBA)))
            .child(inner)
    } else {
        let inner = if let Some(path) = avatar_path {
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
    };

    let item_c = item.clone();
    v_flex()
        .id(id)
        .w(px(if is_circle { 96. } else { 100. }))
        .flex_shrink_0()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.open_search_item(item_c.clone(), cx);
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
                .child(item.title.clone()),
        )
        .child(
            div()
                .w_full()
                .text_center()
                .text_xs()
                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                .whitespace_nowrap()
                .overflow_hidden()
                .child(if item.server_name.is_empty() {
                    "演职人员".to_string()
                } else {
                    item.server_name.clone()
                }),
        )
}

pub fn render_search(
    view: &mut BeaverAppView,
    _window: &mut Window,
    cx: &mut Context<BeaverAppView>,
) -> impl IntoElement {
    let kw = view.search_input.read(cx).value().to_string();
    let is_aggregate = view.search_aggregate;
    let cur_server_name = view.current_server_label();
    let active_kinds = view.search_filter_kinds.clone();
    let matches_filter = |kind: MediaKind| active_kinds.is_empty() || active_kinds.contains(&kind);
    let page_handle = view.scroll_handle_for("page:search");
    let wheel_handle = page_handle.clone();

    // 筛选栏：聚合搜索 | 竖线 | 电影 / 剧 / 集 / 视频 / 频道 / 合集 / 演职人员
    let mut filter_bar = h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .flex_wrap()
        .child(
            chip_button("search-agg-toggle", "聚合搜索", is_aggregate).on_click(cx.listener(
                |this, _, _, cx| {
                    this.toggle_search_aggregate(cx);
                },
            )),
        )
        .child(div().w(px(1.)).h(px(18.)).mx_1().bg(rgba(0xFFFF_FF2E)));

    for &kind in MediaKind::SEARCH_FILTER_KINDS {
        let selected = active_kinds.contains(&kind);
        filter_bar = filter_bar.child(
            chip_button(
                ElementId::Name(format!("search-filter-{kind:?}").into()),
                kind.search_filter_label(),
                selected,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_search_filter(kind, cx);
            })),
        );
    }

    let mut content = v_flex()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .pt(px(82.))
        .pb(px(48.))
        .gap_5()
        .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, cx| {
            match ev.delta {
                ScrollDelta::Lines(lines) => {
                    if lines.y.abs() > 0.001 {
                        let px_dy = f32::from(ev.delta.pixel_delta(window.line_height()).y);
                        this.smooth_scroll.add_delta(
                            "page:search",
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
                    this.smooth_scroll.cancel("page:search");
                    cx.notify();
                }
            }
        }))
        .child(
            v_flex()
                .w_full()
                .px(px(40.))
                .gap_3()
                .child(
                    div()
                        .text_2xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                        .child("搜索"),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap_3()
                        .items_center()
                        .child(div().flex_1().child(Input::new(&view.search_input)))
                        .child(
                            gtv_primary_pill_btn(
                                "search-go",
                                IconName::Search,
                                if view.search_loading {
                                    "搜索中..."
                                } else {
                                    "搜索"
                                },
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.run_search_now(cx);
                            })),
                        ),
                )
                .child(filter_bar),
        );

    if view.servers.is_empty() {
        content = content.child(
            div().w_full().px(px(40.)).child(
                empty_state_card(
                    "尚未连接媒体服务器",
                    "添加 Emby / Jellyfin / 飞牛影视服务器后再进行搜索。",
                )
                .child(
                    div().pt_3().child(
                        gtv_primary_pill_btn("search-add-srv", IconName::Server, "添加媒体服务器")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_add_server_modal(window, cx);
                            })),
                    ),
                ),
            ),
        );
    } else if kw.trim().is_empty() {
        if is_aggregate {
            content = content.child(div().w_full().px(px(40.)).child(empty_state_card(
                "全局聚合搜索",
                "已开启跨服聚合搜索：将并发检索所有已启用的 Emby / Jellyfin / 飞牛影视服务器（自动按 TMDB ID 合并多来源）",
            )));
        } else {
            content = content.child(div().w_full().px(px(40.)).child(empty_state_card(
                format!("在「{cur_server_name}」中搜索"),
                "默认仅检索当前影视库；点击下方「聚合搜索」按钮可跨服并发检索所有已启用服务器，也可按类型筛选结果",
            )));
        }
    } else {
        for warn in &view.search_results.warnings {
            content = content.child(
                div().w_full().px(px(40.)).child(
                    div()
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded_xl()
                        .bg(rgba(0xF59E_0B22))
                        .text_xs()
                        .text_color(rgba(0xFDE6_8AFF))
                        .child(warn.clone()),
                ),
            );
        }

        let visible_merged: Vec<MediaItem> = view
            .search_results
            .merged
            .iter()
            .filter(|it| matches_filter(it.kind))
            .cloned()
            .collect();

        if visible_merged.is_empty() {
            if view.search_loading {
                content = content.child(
                    div()
                        .w_full()
                        .px(px(40.))
                        .py(px(64.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(loading_ring_spinner(28.0, 2.5, view.current_spin_phase())),
                );
            } else {
                content = content.child(div().w_full().px(px(40.)).child(empty_state_card(
                    "暂无匹配结果",
                    "请尝试调整关键词、切换类型筛选或检查服务器连接状态",
                )));
            }
        } else {
            let section_prefix = if is_aggregate {
                "聚合 · "
            } else {
                ""
            };
            // 按 SEARCH_FILTER_KINDS 顺序分类型展示结果
            for &kind in MediaKind::SEARCH_FILTER_KINDS {
                let items: Vec<MediaItem> = visible_merged
                    .iter()
                    .filter(|it| it.kind == kind)
                    .cloned()
                    .collect();
                if items.is_empty() {
                    continue;
                }
                let title = format!("{section_prefix}{}", kind.search_filter_label());
                let hint = if is_aggregate && kind != MediaKind::Person {
                    format!("{} 项（已去重合并）", items.len())
                } else {
                    format!("{} 项", items.len())
                };
                if kind == MediaKind::Person {
                    let mut grid = h_flex().w_full().gap_4().flex_wrap().items_start();
                    for (idx, item) in items.iter().enumerate() {
                        grid = grid.child(render_person_card(
                            view,
                            ElementId::Name(format!("sr-person-{idx}-{}", item.id).into()),
                            item,
                            cx,
                        ));
                    }
                    content = content.child(
                        v_flex()
                            .w_full()
                            .px(px(40.))
                            .gap_3()
                            .child(section_header(title, Some(hint)))
                            .child(grid),
                    );
                } else {
                    let mut grid = h_flex().w_full().gap_4().flex_wrap();
                    let shimmer_phase = view.current_shimmer_phase();
                    for (idx, item) in items.iter().enumerate() {
                        let (poster, _) = view.services.fetch_image(
                            item.poster_url.as_deref(),
                            &item.server_id,
                            false,
                        );
                        let card_shimmer = if poster.is_none()
                            && view.services.is_image_loading(item.poster_url.as_deref())
                        {
                            Some(shimmer_phase)
                        } else {
                            None
                        };
                        let item_c = item.clone();
                        grid = grid.child(
                            poster_card(
                                ElementId::Name(
                                    format!("merged-sr-{kind:?}-{idx}-{}", item.id).into(),
                                ),
                                item,
                                poster,
                                card_shimmer,
                                160.0,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_search_item(item_c.clone(), cx);
                            })),
                        );
                    }
                    content = content.child(
                        v_flex()
                            .w_full()
                            .px(px(40.))
                            .gap_3()
                            .child(section_header(title, Some(hint)))
                            .child(grid),
                    );
                }
            }

            // 未选择任何筛选标签时，顺带展示可能出现的 Season / Unknown 兜底条目
            if active_kinds.is_empty() {
                let others: Vec<MediaItem> = visible_merged
                    .iter()
                    .filter(|it| !MediaKind::SEARCH_FILTER_KINDS.contains(&it.kind))
                    .cloned()
                    .collect();
                if !others.is_empty() {
                    let mut grid = h_flex().w_full().gap_4().flex_wrap();
                    let shimmer_phase = view.current_shimmer_phase();
                    for (idx, item) in others.iter().enumerate() {
                        let (poster, _) = view.services.fetch_image(
                            item.poster_url.as_deref(),
                            &item.server_id,
                            false,
                        );
                        let card_shimmer = if poster.is_none()
                            && view.services.is_image_loading(item.poster_url.as_deref())
                        {
                            Some(shimmer_phase)
                        } else {
                            None
                        };
                        let item_c = item.clone();
                        grid = grid.child(
                            poster_card(
                                ElementId::Name(format!("merged-sr-other-{idx}-{}", item.id).into()),
                                item,
                                poster,
                                card_shimmer,
                                160.0,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_search_item(item_c.clone(), cx);
                            })),
                        );
                    }
                    content = content.child(
                        v_flex()
                            .w_full()
                            .px(px(40.))
                            .gap_3()
                            .child(section_header("其他", Some(format!("{} 项", others.len()))))
                            .child(grid),
                    );
                }
            }

            if is_aggregate || view.search_results.groups.len() > 1 {
                for group in &view.search_results.groups {
                    let filtered_items: Vec<&MediaItem> = group
                        .items
                        .iter()
                        .filter(|it| matches_filter(it.kind))
                        .collect();
                    if filtered_items.is_empty() {
                        continue;
                    }
                    let mut row_inner = h_flex()
                        .flex_shrink_0()
                        .items_start()
                        .px(px(40.))
                        .gap_3();
                    for (idx, item) in filtered_items.iter().enumerate() {
                        if item.kind == MediaKind::Person {
                            row_inner = row_inner.child(render_person_card(
                                view,
                                ElementId::Name(
                                    format!("sr-{}-p-{idx}-{}", group.server_id, item.id).into(),
                                ),
                                item,
                                cx,
                            ));
                        } else {
                            let (poster, _) = view.services.fetch_image(
                                item.poster_url.as_deref(),
                                &item.server_id,
                                false,
                            );
                            let card_shimmer = if poster.is_none()
                                && view.services.is_image_loading(item.poster_url.as_deref())
                            {
                                Some(view.current_shimmer_phase())
                            } else {
                                None
                            };
                            let item_c = (*item).clone();
                            row_inner = row_inner.child(
                                poster_card(
                                    ElementId::Name(
                                        format!("sr-{}-{idx}-{}", group.server_id, item.id).into(),
                                    ),
                                    item,
                                    poster,
                                    card_shimmer,
                                    148.0,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_search_item(item_c.clone(), cx);
                                })),
                            );
                        }
                    }
                    let row = div()
                        .id(ElementId::Name(format!("sr-grp-{}", group.server_id).into()))
                        .flex()
                        .flex_row()
                        .items_start()
                        .w_full()
                        .min_w_0()
                        .overflow_x_scroll()
                        .restrict_scroll_to_axis()
                        .pt(px(2.))
                        .pb_1()
                        .child(row_inner);
                    content = content.child(
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .gap_2p5()
                            .child(div().w_full().px(px(40.)).child(section_header(
                                format!("{} · {}", group.server_name, group.kind.display_name()),
                                Some(format!("{} 项", filtered_items.len())),
                            )))
                            .child(row),
                    );
                }
            }
        }
    }

    div()
        .relative()
        .size_full()
        .bg(rgba(CANVAS_BG_RGBA))
        .child(
            v_flex()
                .id("search-scroll")
                .size_full()
                .min_w_0()
                .overflow_y_scroll()
                .overflow_x_hidden()
                .restrict_scroll_to_axis()
                .track_scroll(&page_handle)
                .child(content),
        )
        .child(
            Scrollbar::vertical(&page_handle)
                .id("sb-search-page")
                .mode(ScrollbarMode::Hover),
        )
}
