use std::collections::BTreeSet;

use beaver_core::ItemSortBy;
use beaver_ui_kit::{
    CANVAS_BG_RGBA, GTV_TEXT_PRIMARY_RGBA, GTV_TEXT_SECONDARY_RGBA, chip_button,
    cinematic_loading_view, empty_state_card, fallback_palette_for_title, gtv_primary_pill_btn,
    poster_card,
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

const DEFAULT_GENRES: &[&str] = &[
    "科幻",
    "动画",
    "剧情",
    "奇幻",
    "动作",
    "悬疑",
    "冒险",
    "喜剧",
    "动漫电影",
];

const DEFAULT_YEARS: &[i32] = &[2026, 2025, 2024, 2023, 2022, 2020, 2017, 2015, 2014];

pub fn render_library(
    view: &mut BeaverAppView,
    server_id: &str,
    _library_id: &str,
    library_name: &str,
    window: &mut Window,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    if view.library_loading && view.library_items.is_empty() {
        let pal = fallback_palette_for_title(library_name);
        return cinematic_loading_view(pal.ambient_glow_rgba, view.current_spin_phase())
            .into_any_element();
    }
    let all_items = std::sync::Arc::clone(&view.library_items);

    // 汇总候选类型（优先当前列表实际出现的类型，补充常用兜底类型，确保已选中项始终可见）
    let mut genre_options: Vec<String> = Vec::new();
    for item in all_items.iter() {
        for g in &item.genres {
            if !genre_options.iter().any(|x| x == g) && genre_options.len() < 10 {
                genre_options.push(g.clone());
            }
        }
    }
    for &g in DEFAULT_GENRES {
        if !genre_options.iter().any(|x| x == g) && genre_options.len() < 10 {
            genre_options.push(g.to_string());
        }
    }
    if let Some(active_g) = &view.library_query.genre
        && !genre_options.iter().any(|x| x == active_g)
    {
        genre_options.insert(0, active_g.clone());
    }

    // 汇总候选年份（按降序排列，确保已选中年份始终可见）
    let mut year_set: BTreeSet<i32> = DEFAULT_YEARS.iter().copied().collect();
    for item in all_items.iter() {
        if let Some(y) = item.year {
            year_set.insert(y);
        }
    }
    if let Some(active_y) = view.library_query.year {
        year_set.insert(active_y);
    }
    let year_options: Vec<i32> = year_set.into_iter().rev().take(10).collect();

    // 使用索引列表避免滚动每帧深拷贝数百个 MediaItem
    let only_unplayed = view.library_query.only_unplayed;
    let visible_indices: Vec<usize> = all_items
        .iter()
        .enumerate()
        .filter(|(_, i)| !only_unplayed || !i.played)
        .map(|(idx, _)| idx)
        .collect();

    let total_display = view.library_total.max(visible_indices.len());

    // 自适应列数（全宽画布扣除左右 40px 内边距，卡片含 Focus Ring 宽 176px）
    let avail_width = (f32::from(window.viewport_size().width) - 88.0).max(400.0);
    let card_width = 172.0f32;
    let gap = 16.0f32;
    let cols = (((avail_width + gap) / (card_width + 4.0 + gap)).floor() as usize).clamp(2, 10);
    let row_count = visible_indices.len().div_ceil(cols);

    let has_active_filter = view.library_query.genre.is_some()
        || view.library_query.year.is_some()
        || view.library_query.only_unplayed
        || view.library_query.only_favorite;

    // 第一行：排序 + 状态筛选 + 重置
    let mut sort_row = h_flex().gap_2().items_center().flex_wrap();
    for &sb in ItemSortBy::ALL {
        let active = view.library_query.sort_by == sb;
        sort_row = sort_row.child(
            chip_button(
                ElementId::Name(format!("lib-sort-{}", sb.display_name()).into()),
                sb.display_name(),
                active,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.library_query.sort_by = sb;
                this.reload_current_library(false, cx);
            })),
        );
    }
    sort_row = sort_row
        .child(
            chip_button(
                "lib-sort-dir",
                if view.library_query.sort_desc {
                    "降序 ↓"
                } else {
                    "升序 ↑"
                },
                false,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.library_query.sort_desc = !this.library_query.sort_desc;
                this.reload_current_library(false, cx);
            })),
        )
        .child(
            chip_button("lib-unplayed", "仅看未看", view.library_query.only_unplayed).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.library_query.only_unplayed = !this.library_query.only_unplayed;
                    this.reload_current_library(false, cx);
                }),
            ),
        )
        .child(
            chip_button("lib-fav-only", "仅看收藏", view.library_query.only_favorite).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.library_query.only_favorite = !this.library_query.only_favorite;
                    this.reload_current_library(false, cx);
                }),
            ),
        )
        .when(has_active_filter, |row| {
            row.child(chip_button("lib-reset-filters", "重置筛选", false).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.library_query.genre = None;
                    this.library_query.year = None;
                    this.library_query.only_unplayed = false;
                    this.library_query.only_favorite = false;
                    this.reload_current_library(false, cx);
                }),
            ))
        });

    // 第二行：类型筛选条
    let mut genre_row = h_flex().gap_2().items_center().flex_wrap().child(
        div()
            .text_xs()
            .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
            .child("类型："),
    );
    genre_row = genre_row.child(
        chip_button("lib-genre-all", "全部类型", view.library_query.genre.is_none()).on_click(
            cx.listener(move |this, _, _, cx| {
                this.library_query.genre = None;
                this.reload_current_library(false, cx);
            }),
        ),
    );
    for (idx, g) in genre_options.into_iter().enumerate() {
        let active = view.library_query.genre.as_deref() == Some(g.as_str());
        let g_click = g.clone();
        genre_row = genre_row.child(
            chip_button(
                ElementId::Name(format!("lib-genre-{idx}").into()),
                g,
                active,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.library_query.genre.as_deref() == Some(g_click.as_str()) {
                    this.library_query.genre = None;
                } else {
                    this.library_query.genre = Some(g_click.clone());
                }
                this.reload_current_library(false, cx);
            })),
        );
    }

    // 第三行：年份筛选条
    let mut year_row = h_flex().gap_2().items_center().flex_wrap().child(
        div()
            .text_xs()
            .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
            .child("年份："),
    );
    year_row = year_row.child(
        chip_button("lib-year-all", "全部年份", view.library_query.year.is_none()).on_click(
            cx.listener(move |this, _, _, cx| {
                this.library_query.year = None;
                this.reload_current_library(false, cx);
            }),
        ),
    );
    for y in year_options {
        let active = view.library_query.year == Some(y);
        year_row = year_row.child(
            chip_button(
                ElementId::Name(format!("lib-year-{y}").into()),
                y.to_string(),
                active,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.library_query.year == Some(y) {
                    this.library_query.year = None;
                } else {
                    this.library_query.year = Some(y);
                }
                this.reload_current_library(false, cx);
            })),
        );
    }

    let services = view.services.clone();
    let weak_view = cx.entity().downgrade();
    let shimmer_phase = view.current_shimmer_phase();
    let lib_scroll_handle = view.library_scroll_handle.clone();
    let lib_base_handle = view.library_base_scroll_handle();

    let body = if visible_indices.is_empty() {
        let mut empty = empty_state_card(
            if view.servers.is_empty() {
                "尚未连接媒体服务器"
            } else if view.library_loading {
                "正在加载媒体库..."
            } else {
                "当前筛选条件下暂无影片"
            },
            if view.servers.is_empty() {
                "添加 Emby / Jellyfin / 飞牛影视服务器即可浏览片库。".to_string()
            } else {
                format!("服务器：{server_id} · 尝试调整筛选条件或点击重置筛选")
            },
        );
        if view.servers.is_empty() {
            empty = empty.child(
                div().pt_3().child(
                    gtv_primary_pill_btn("lib-add-srv", IconName::Server, "添加媒体服务器")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_add_server_modal(window, cx);
                        })),
                ),
            );
        }
        empty.into_any_element()
    } else {
        let wheel_view = weak_view.clone();
        let wheel_base = lib_base_handle.clone();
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
                                        let px_dy =
                                            f32::from(ev.delta.pixel_delta(window.line_height()).y);
                                        this.smooth_scroll.add_delta(
                                            "page:library",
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
                                    this.smooth_scroll.cancel("page:library");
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

        let grid = uniform_list("library-virtual-grid", row_count, move |range, _window, _cx| {
            let mut rows = Vec::with_capacity(range.len());
            for row_idx in range {
                let start = row_idx * cols;
                let end = (start + cols).min(visible_indices.len());
                let mut row_el = h_flex().w_full().gap(px(gap)).pb(px(18.));
                for pos in start..end {
                    let item = &all_items[visible_indices[pos]];
                    let (poster_path, _) =
                        services.fetch_image(item.poster_url.as_deref(), &item.server_id, false);
                    let card_shimmer = if poster_path.is_none()
                        && services.is_image_loading(item.poster_url.as_deref())
                    {
                        Some(shimmer_phase)
                    } else {
                        None
                    };
                    let wv = weak_view.clone();
                    let item_click = item.clone();
                    row_el = row_el.child(
                        poster_card(
                            ElementId::Name(format!("grid-{pos}-{}", item.id).into()),
                            item,
                            poster_path,
                            card_shimmer,
                            card_width,
                        )
                        .on_click(move |_, _, cx| {
                            let _ = wv.update(cx, |this, cx| {
                                this.open_detail(item_click.clone(), cx);
                            });
                        }),
                    );
                }
                rows.push(row_el);
            }
            rows
        })
        .track_scroll(&lib_scroll_handle)
        .size_full();

        div()
            .relative()
            .flex_1()
            .w_full()
            .min_h_0()
            .child(wheel_hook)
            .child(grid)
            .child(
                Scrollbar::vertical(&lib_base_handle)
                    .id("sb-library-page")
                    .mode(ScrollbarMode::Hover),
            )
            .into_any_element()
    };

    v_flex()
        .size_full()
        .bg(rgba(CANVAS_BG_RGBA))
        .pt(px(80.))
        .px(px(40.))
        .pb(px(28.))
        .gap_3()
        .child(
            v_flex()
                .w_full()
                .gap_0p5()
                .child(
                    div()
                        .text_2xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                        .child(library_name.to_string()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                        .child(format!("共 {total_display} 部 · {cols} 列自适应")),
                ),
        )
        .child(v_flex().w_full().gap_2().child(sort_row).child(genre_row).child(year_row))
        .child(body)
        .into_any_element()
}
