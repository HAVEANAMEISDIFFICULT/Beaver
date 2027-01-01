use std::sync::Arc;

use beaver_ui_kit::{
    CANVAS_BG_RGBA, GTV_TEXT_PRIMARY_RGBA, GTV_TEXT_SECONDARY_RGBA, cinematic_loading_view,
    empty_state_card, fallback_palette_for_title, gtv_primary_pill_btn, poster_card,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    h_flex,
    scroll::{Scrollbar, ScrollbarMode},
    v_flex,
};
use gpui_kit::*;

use crate::app_ui::BeaverAppView;
use crate::motion::ScrollAxis;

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
    let fav_scroll_handle = view.favorites_scroll_handle.clone();
    let fav_base_handle = view.favorites_base_scroll_handle();
    let services = view.services.clone();
    let weak_view = cx.entity().downgrade();
    let shimmer_phase = view.current_shimmer_phase();

    let header = v_flex()
        .w_full()
        .gap_4()
        .child(
            h_flex()
                .w_full()
                .justify_between()
                .items_end()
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
                            format!("共 {} 部", items.len())
                        }),
                ),
        )
        .children(view.favorite_warnings.iter().map(|warn| {
            div()
                .w_full()
                .px_3()
                .py_2()
                .rounded_lg()
                .bg(rgba(0xF59E_0B22))
                .text_xs()
                .text_color(rgba(0xFDE6_8AFF))
                .child(warn.clone())
        }));

    let body = if items.is_empty() {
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
                "在任意影片详情页点击「收藏」后，它们会集中出现在这里。"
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
        empty.into_any_element()
    } else {
        let avail_width = (f32::from(window.viewport_size().width) - 88.0).max(400.0);
        let card_width = 168.0f32;
        let gap = 18.0f32;
        let cols = (((avail_width + gap) / (card_width + 4.0 + gap)).floor() as usize).clamp(2, 10);
        let row_count = items.len().div_ceil(cols);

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
                                        let px_dy =
                                            f32::from(ev.delta.pixel_delta(window.line_height()).y);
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

        let grid = uniform_list("favorites-virtual-grid", row_count, move |range, _window, _cx| {
            let mut rows = Vec::with_capacity(range.len());
            for row_idx in range {
                let start = row_idx * cols;
                let end = (start + cols).min(items.len());
                let mut row_el = h_flex().w_full().gap(px(gap)).pb(px(18.));
                for idx in start..end {
                    let item = &items[idx];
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
                            ElementId::Name(format!("fav-{idx}-{}", item.id).into()),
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

    v_flex()
        .size_full()
        .bg(rgba(CANVAS_BG_RGBA))
        .pt(px(80.))
        .px(px(40.))
        .pb(px(28.))
        .gap_5()
        .child(header)
        .child(body)
        .into_any_element()
}
