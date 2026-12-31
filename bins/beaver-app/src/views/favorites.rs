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
    _window: &mut Window,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    if view.favorites_loading && view.favorite_items.is_empty() {
        let pal = fallback_palette_for_title("我的收藏");
        return cinematic_loading_view(pal.ambient_glow_rgba, view.current_spin_phase())
            .into_any_element();
    }
    let items = view.favorite_items.clone();

    let page_handle = view.scroll_handle_for("page:favorites");
    let wheel_handle = page_handle.clone();

    let mut content = v_flex()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .pt(px(80.))
        .px(px(40.))
        .pb(px(44.))
        .gap_5()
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
        );

    for warn in &view.favorite_warnings {
        content = content.child(
            div()
                .w_full()
                .px_3()
                .py_2()
                .rounded_lg()
                .bg(rgba(0xF59E_0B22))
                .text_xs()
                .text_color(rgba(0xFDE6_8AFF))
                .child(warn.clone()),
        );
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
        content = content.child(empty);
    } else {
        let mut grid = h_flex().w_full().gap(px(18.)).flex_wrap();
        let shimmer_phase = view.current_shimmer_phase();
        for (idx, item) in items.iter().enumerate() {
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
            grid = grid.child(
                poster_card(
                    ElementId::Name(format!("fav-{idx}-{}", item.id).into()),
                    item,
                    poster_path,
                    card_shimmer,
                    168.0,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_detail(item_c.clone(), cx);
                })),
            );
        }
        content = content.child(grid);
    }

    div()
        .relative()
        .size_full()
        .bg(rgba(CANVAS_BG_RGBA))
        .child(
            v_flex()
                .id("favorites-scroll")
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
                .id("sb-favorites-page")
                .mode(ScrollbarMode::Hover),
        )
        .into_any_element()
}
