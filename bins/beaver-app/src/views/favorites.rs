use std::collections::HashMap;
use std::sync::Arc;

use beaver_core::{FavoriteSortBy, MediaItem, MediaKind, compare_favorite_items};
use beaver_ui_kit::{
    CANVAS_BG_RGBA, GTV_TEXT_PRIMARY_RGBA, GTV_TEXT_SECONDARY_RGBA, chip_button,
    cinematic_loading_view, empty_state_card, fallback_palette_for_title, favorite_episode_card,
    floating_circle_btn, gtv_primary_pill_btn, poster_card,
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

/// 收藏页分类（匹配 Hills「收藏的电影 / 收藏的剧 / 收藏的集 / 其他收藏」）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FavoriteCategory {
    Movies,
    Series,
    Episodes,
    Others,
}

impl FavoriteCategory {
    pub fn title(self) -> &'static str {
        match self {
            Self::Movies => "收藏的电影",
            Self::Series => "收藏的剧",
            Self::Episodes => "收藏的集",
            Self::Others => "其他收藏",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Movies => "movies",
            Self::Series => "series",
            Self::Episodes => "episodes",
            Self::Others => "others",
        }
    }

    pub fn matches(self, kind: MediaKind) -> bool {
        match self {
            Self::Movies => kind == MediaKind::Movie,
            Self::Series => kind == MediaKind::Series,
            Self::Episodes => kind == MediaKind::Episode,
            Self::Others => !matches!(kind, MediaKind::Movie | MediaKind::Series | MediaKind::Episode),
        }
    }
}

fn sorted_category_indices(
    all_items: &[MediaItem],
    category: FavoriteCategory,
    sort_by: FavoriteSortBy,
    sort_desc: bool,
    local_last_played: &HashMap<(String, String), String>,
) -> Vec<usize> {
    let mut indices: Vec<usize> = all_items
        .iter()
        .enumerate()
        .filter(|(_, it)| category.matches(it.kind))
        .map(|(idx, _)| idx)
        .collect();
    indices.sort_by(|&ia, &ib| {
        compare_favorite_items(
            &all_items[ia],
            &all_items[ib],
            sort_by,
            sort_desc,
            local_last_played,
        )
    });
    indices
}

fn render_sort_bar(
    sort_by: FavoriteSortBy,
    sort_desc: bool,
    cx: &mut Context<BeaverAppView>,
) -> impl IntoElement {
    let mut bar = h_flex().items_center().gap_2().flex_wrap();
    for &opt in FavoriteSortBy::ALL {
        let active = sort_by == opt;
        bar = bar.child(
            chip_button(
                ElementId::Name(format!("fav-sort-{opt:?}").into()),
                opt.display_name(),
                active,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.app_settings.favorite_sort_by == opt {
                    this.app_settings.favorite_sort_desc = !this.app_settings.favorite_sort_desc;
                } else {
                    this.app_settings.favorite_sort_by = opt;
                    // 切换至名称默认升序，其余时间类维度默认降序（最新在前）
                    this.app_settings.favorite_sort_desc = opt != FavoriteSortBy::Name;
                }
                this.save_app_settings(None, cx);
            })),
        );
    }

    let order_label = if sort_desc { "降序" } else { "升序" };
    let order_icon = if sort_desc {
        IconName::ArrowDown
    } else {
        IconName::ArrowUp
    };
    bar.child(
        h_flex()
            .id("fav-sort-order-btn")
            .h(px(32.))
            .px_3()
            .gap_1()
            .rounded_full()
            .items_center()
            .cursor_pointer()
            .bg(rgba(0x1C1F_26E0))
            .border_1()
            .border_color(rgba(0xFFFF_FF20))
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
            .hover(|s| s.bg(rgba(0x2A2E_37F0)).border_color(rgba(0xFFFF_FF3E)))
            .child(order_icon)
            .child(order_label)
            .on_click(cx.listener(|this, _, _, cx| {
                this.app_settings.favorite_sort_desc = !this.app_settings.favorite_sort_desc;
                this.save_app_settings(None, cx);
            })),
    )
}

fn render_category_hrow(
    view: &mut BeaverAppView,
    category: FavoriteCategory,
    all_items: &[MediaItem],
    indices: &[usize],
    shimmer_phase: f32,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    let row_key = format!("row:fav-{}", category.slug());
    let row_handle = view.scroll_handle_for(&row_key);
    let wheel_h = row_handle.clone();
    let left_h = row_handle.clone();
    let right_h = row_handle.clone();
    let rk_wheel = row_key.clone();
    let rk_left = row_key.clone();
    let rk_right = row_key.clone();
    let cur_x = f32::from(row_handle.offset().x);
    let max_x = f32::from(row_handle.max_offset().x).max(0.0);
    let is_episode = category == FavoriteCategory::Episodes;

    let mut inner = h_flex()
        .flex_shrink_0()
        .items_start()
        .px(px(40.))
        .gap(px(if is_episode { 16. } else { 14. }))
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

    for (pos, &idx) in indices.iter().enumerate() {
        let item = &all_items[idx];
        let item_c = item.clone();
        let card = if is_episode {
            let img_url = item
                .episode_still_url()
                .or(item.backdrop_url.as_deref())
                .or(item.poster_url.as_deref());
            let (img_path, _) = view.services.fetch_image(img_url, &item.server_id, false);
            let card_shimmer = if img_path.is_none() && view.services.is_image_loading(img_url) {
                Some(shimmer_phase)
            } else {
                None
            };
            favorite_episode_card(
                ElementId::Name(format!("fav-ep-{pos}-{}", item.id).into()),
                item,
                img_path,
                card_shimmer,
            )
        } else {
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
            poster_card(
                ElementId::Name(format!("fav-{}-{pos}-{}", category.slug(), item.id).into()),
                item,
                poster_path,
                card_shimmer,
                168.0,
            )
        };
        inner = inner.child(card.on_click(cx.listener(move |this, _, _, cx| {
            this.open_detail(item_c.clone(), cx);
        })));
    }

    let scroller = div()
        .id(ElementId::Name(format!("fav-hscroll-{}", category.slug()).into()))
        .flex()
        .flex_row()
        .items_start()
        .w_full()
        .min_w_0()
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .track_scroll(&row_handle)
        .pt(px(2.))
        .pb(px(4.))
        .child(inner);

    let show_arrows = max_x > 2.0 || if is_episode { indices.len() >= 3 } else { indices.len() >= 5 };
    let at_left = cur_x >= -1.0;
    let at_right = max_x > 2.0 && cur_x <= -(max_x - 1.0);
    let arrow_top = if is_episode { 70.0 } else { 114.0 };

    let header = h_flex()
        .id(ElementId::Name(format!("fav-cat-hdr-{}", category.slug()).into()))
        .gap_1()
        .items_center()
        .cursor_pointer()
        .hover(|s| s.opacity(0.82))
        .child(
            div()
                .text_lg()
                .font_weight(FontWeight::BOLD)
                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                .child(category.title()),
        )
        .child(
            div()
                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                .child(IconName::ChevronRight),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.favorite_category_filter = Some(category);
            this.smooth_scroll.cancel("page:favorites");
            this.favorites_base_scroll_handle()
                .set_offset(point(px(0.), px(0.)));
            cx.notify();
        }));

    v_flex()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .gap_2p5()
        .child(div().w_full().px(px(40.)).flex().items_center().child(header))
        .child(
            div()
                .relative()
                .w_full()
                .min_w_0()
                .child(scroller)
                .when(show_arrows && !at_left, |d| {
                    d.child(
                        floating_circle_btn(
                            ElementId::Name(format!("fav-left-{}", category.slug()).into()),
                            32.0,
                        )
                        .absolute()
                        .left(px(14.))
                        .top(px(arrow_top))
                        .child(IconName::ChevronLeft)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.smooth_scroll.add_delta(
                                &rk_left,
                                &left_h,
                                ScrollAxis::Horizontal,
                                600.0,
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
                            ElementId::Name(format!("fav-right-{}", category.slug()).into()),
                            32.0,
                        )
                        .absolute()
                        .right(px(14.))
                        .top(px(arrow_top))
                        .child(IconName::ChevronRight)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.smooth_scroll.add_delta(
                                &rk_right,
                                &right_h,
                                ScrollAxis::Horizontal,
                                -600.0,
                                11.5,
                            );
                            cx.stop_propagation();
                            cx.notify();
                        })),
                    )
                }),
        )
        .into_any_element()
}

pub fn render_favorites(
    view: &mut BeaverAppView,
    window: &mut Window,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    if view.favorites_loading && view.favorite_items.is_empty() {
        let pal = fallback_palette_for_title("我的收藏");
        return cinematic_loading_view(pal.ambient_glow_rgba, view.current_spin_phase())
            .into_any_element();
    }

    let items = Arc::clone(&view.favorite_items);
    let sort_by = view.app_settings.favorite_sort_by;
    let sort_desc = view.app_settings.favorite_sort_desc;
    let active_category = view.favorite_category_filter;
    let shimmer_phase = view.current_shimmer_phase();

    let warnings_bar: Vec<AnyElement> = view
        .favorite_warnings
        .iter()
        .map(|warn| {
            div()
                .w_full()
                .px_3()
                .py_2()
                .rounded_lg()
                .bg(rgba(0xF59E_0B22))
                .text_xs()
                .text_color(rgba(0xFDE6_8AFF))
                .child(warn.clone())
                .into_any_element()
        })
        .collect();

    // 展开某一个分类时使用 `uniform_list` 虚拟网格全量展示
    if let Some(cat) = active_category {
        let cat_indices =
            sorted_category_indices(&items, cat, sort_by, sort_desc, &view.item_last_watched);
        let fav_scroll_handle = view.favorites_scroll_handle.clone();
        let fav_base_handle = view.favorites_base_scroll_handle();
        let services = view.services.clone();
        let weak_view = cx.entity().downgrade();
        let is_episode = cat == FavoriteCategory::Episodes;

        let header = v_flex()
            .w_full()
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .flex_wrap()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_3()
                            .child(
                                h_flex()
                                    .id("fav-cat-back")
                                    .h(px(32.))
                                    .px_3()
                                    .gap_1()
                                    .rounded_full()
                                    .items_center()
                                    .cursor_pointer()
                                    .bg(rgba(0x1C1F_26E0))
                                    .border_1()
                                    .border_color(rgba(0xFFFF_FF20))
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                                    .hover(|s| s.bg(rgba(0x2A2E_37F0)).border_color(rgba(0xFFFF_FF3E)))
                                    .child(IconName::ArrowLeft)
                                    .child("全部")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.favorite_category_filter = None;
                                        this.smooth_scroll.cancel("page:favorites");
                                        this.scroll_handle_for("page:favorites")
                                            .set_offset(point(px(0.), px(0.)));
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .text_2xl()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                                    .child(cat.title()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                                    .child(format!("共 {} 项", cat_indices.len())),
                            ),
                    )
                    .child(render_sort_bar(sort_by, sort_desc, cx)),
            )
            .children(warnings_bar);

        let avail_width = (f32::from(window.viewport_size().width) - 88.0).max(400.0);
        let card_width = if is_episode { 280.0f32 } else { 168.0f32 };
        let gap = 18.0f32;
        let cols = (((avail_width + gap) / (card_width + 4.0 + gap)).floor() as usize).clamp(1, 10);
        let row_count = cat_indices.len().div_ceil(cols);

        let body = if cat_indices.is_empty() {
            empty_state_card("该分类暂无收藏", "在详情页点击收藏后会自动出现在这里。")
                .into_any_element()
        } else {
            let wheel_view = weak_view.clone();
            let wheel_base = fav_base_handle.clone();
            let wheel_hook = canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let wv = wheel_view.clone();
                    let bh = wheel_base.clone();
                    window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx| {
                        if !phase.capture() || !bounds.contains(&ev.position) {
                            return;
                        }
                        let handled = wv
                            .update(cx, |this, cx| {
                                if this.server_menu_open || this.active_server_modal.is_some() {
                                    return false;
                                }
                                match ev.delta {
                                    ScrollDelta::Lines(lines) => {
                                        if lines.y.abs() > 0.001 {
                                            let px_dy = f32::from(
                                                ev.delta.pixel_delta(window.line_height()).y,
                                            );
                                            this.smooth_scroll.add_delta(
                                                "page:favorites",
                                                &bh,
                                                ScrollAxis::Vertical,
                                                px_dy * 1.9,
                                                13.0,
                                            );
                                            cx.notify();
                                            true
                                        } else {
                                            false
                                        }
                                    }
                                    ScrollDelta::Pixels(_) => {
                                        this.smooth_scroll.cancel("page:favorites");
                                        cx.notify();
                                        false
                                    }
                                }
                            })
                            .unwrap_or(false);
                        if handled {
                            cx.stop_propagation();
                        }
                    });
                },
            )
            .absolute()
            .size_full();

            let grid =
                uniform_list("favorites-virtual-grid", row_count, move |range, _window, _cx| {
                    let mut rows = Vec::with_capacity(range.len());
                    for row_idx in range {
                        let start = row_idx * cols;
                        let end = (start + cols).min(cat_indices.len());
                        let mut row_el = h_flex().w_full().gap(px(gap)).pb(px(18.));
                        for pos in start..end {
                            let item = &items[cat_indices[pos]];
                            let wv = weak_view.clone();
                            let item_click = item.clone();
                            let card = if is_episode {
                                let img_url = item
                                    .episode_still_url()
                                    .or(item.backdrop_url.as_deref())
                                    .or(item.poster_url.as_deref());
                                let (img_path, _) =
                                    services.fetch_image(img_url, &item.server_id, false);
                                let card_shimmer =
                                    if img_path.is_none() && services.is_image_loading(img_url) {
                                        Some(shimmer_phase)
                                    } else {
                                        None
                                    };
                                favorite_episode_card(
                                    ElementId::Name(format!("fav-grid-ep-{pos}-{}", item.id).into()),
                                    item,
                                    img_path,
                                    card_shimmer,
                                )
                            } else {
                                let (poster_path, _) = services.fetch_image(
                                    item.poster_url.as_deref(),
                                    &item.server_id,
                                    false,
                                );
                                let card_shimmer = if poster_path.is_none()
                                    && services.is_image_loading(item.poster_url.as_deref())
                                {
                                    Some(shimmer_phase)
                                } else {
                                    None
                                };
                                poster_card(
                                    ElementId::Name(format!("fav-grid-{pos}-{}", item.id).into()),
                                    item,
                                    poster_path,
                                    card_shimmer,
                                    card_width,
                                )
                            };
                            row_el = row_el.child(card.on_click(move |_, _, cx| {
                                let _ = wv.update(cx, |this, cx| {
                                    this.open_detail(item_click.clone(), cx);
                                });
                            }));
                        }
                        rows.push(row_el);
                    }
                    rows
                })
                .track_scroll(&fav_scroll_handle)
                .size_full();

            div()
                .relative()
                .flex_1()
                .w_full()
                .min_h_0()
                .child(wheel_hook)
                .child(grid)
                .child(
                    Scrollbar::vertical(&fav_base_handle)
                        .id("sb-favorites-page")
                        .mode(ScrollbarMode::Hover),
                )
                .into_any_element()
        };

        return v_flex()
            .size_full()
            .bg(rgba(CANVAS_BG_RGBA))
            .pt(px(80.))
            .px(px(40.))
            .pb(px(28.))
            .gap_5()
            .child(header)
            .child(body)
            .into_any_element();
    }

    // 默认总览模式：Hills 风格按「收藏的电影 / 收藏的剧 / 收藏的集 / 其他收藏」全宽通栏分类横排
    let page_handle = view.scroll_handle_for("page:favorites");
    let wheel_handle = page_handle.clone();
    let local_played = view.item_last_watched.clone();

    let mut content = v_flex()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .pt(px(80.))
        .pb(px(48.))
        .gap_6()
        .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, cx| {
            match ev.delta {
                ScrollDelta::Lines(lines) => {
                    if lines.y.abs() > 0.001 {
                        let px_dy = f32::from(ev.delta.pixel_delta(window.line_height()).y);
                        this.smooth_scroll.add_delta(
                            "page:favorites",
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
                    this.smooth_scroll.cancel("page:favorites");
                    cx.notify();
                }
            }
        }))
        .child(
            h_flex()
                .w_full()
                .px(px(40.))
                .items_center()
                .justify_between()
                .gap_4()
                .flex_wrap()
                .child(
                    h_flex()
                        .items_baseline()
                        .gap_3()
                        .child(
                            div()
                                .text_2xl()
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                                .child("我的收藏"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                                .child(if view.favorites_loading {
                                    "正在加载...".into()
                                } else {
                                    format!("共 {} 项", items.len())
                                }),
                        ),
                )
                .child(render_sort_bar(sort_by, sort_desc, cx)),
        );

    for warn_el in warnings_bar {
        content = content.child(div().w_full().px(px(40.)).child(warn_el));
    }

    if items.is_empty() {
        let mut empty = empty_state_card(
            if view.servers.is_empty() {
                "尚未连接媒体服务器"
            } else if view.favorites_loading {
                "正在从服务器获取收藏列表..."
            } else {
                "还没有收藏影片"
            },
            if view.servers.is_empty() {
                "添加 Emby / Jellyfin / 飞牛影视服务器即可开始使用。"
            } else {
                "在任意影片详情页点击「收藏」后，它们会按分类出现在这里。"
            },
        );
        if view.servers.is_empty() {
            empty = empty.child(
                div().pt_3().child(
                    gtv_primary_pill_btn("fav-add-srv", IconName::Server, "添加媒体服务器")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_add_server_modal(window, cx);
                        })),
                ),
            );
        }
        content = content.child(div().w_full().px(px(40.)).child(empty));
    } else {
        let categories = [
            FavoriteCategory::Movies,
            FavoriteCategory::Series,
            FavoriteCategory::Episodes,
            FavoriteCategory::Others,
        ];
        for cat in categories {
            let indices = sorted_category_indices(&items, cat, sort_by, sort_desc, &local_played);
            if indices.is_empty() {
                continue;
            }
            content = content.child(render_category_hrow(
                view,
                cat,
                &items,
                &indices,
                shimmer_phase,
                cx,
            ));
        }
    }

    div()
        .relative()
        .size_full()
        .bg(rgba(CANVAS_BG_RGBA))
        .child(
            v_flex()
                .id("favorites-overview-scroll")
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
                .id("sb-favorites-overview")
                .mode(ScrollbarMode::Hover),
        )
        .into_any_element()
}
