use std::time::Instant;

use beaver_core::{
    ProviderKind, ProxyMode, ServerConfig, ServerListMode, ServerListSort, ServerRoute,
};
use beaver_ui_kit::{
    GTV_INK_DARK_RGBA, GTV_PILL_WHITE_RGBA, GTV_SURFACE_ALT_RGBA, GTV_TEXT_PRIMARY_RGBA,
    GTV_TEXT_SECONDARY_RGBA, chip_button, gtv_primary_pill_btn, gtv_secondary_pill_btn,
    provider_logo_image,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    label::Label,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use uuid::Uuid;

use crate::app_ui::BeaverAppView;
use crate::state::AppRoute;

/// 主页服务器管理居中模态弹窗类型
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerModal {
    Add,
    Edit(String),
    Rename(String),
    ChangePassword(String),
    Routes(String),
    Stats(String),
    History(String),
    ConfirmDelete(String),
}

const POPOVER_BG_RGBA: u32 = 0x1D20_26FA;
const POPOVER_CARD_RGBA: u32 = 0x2B2F_37CC;
const POPOVER_CARD_ACTIVE_RGBA: u32 = 0x353A_44E6;
const MENU_BG_RGBA: u32 = 0x2326_2CFA;
const MODAL_BG_RGBA: u32 = 0x171A_20FA;

/// 将 RFC3339 时间戳格式化为简洁中文相对观看日期（如「今天看过 / 昨天看过 / 3天前看过」）
pub fn format_relative_watch_date(rfc3339: &str) -> String {
    let Ok(dt) = chrono::DateTime::parse_from_rfc3339(rfc3339) else {
        return "最近看过".to_string();
    };
    let local_date = dt.with_timezone(&chrono::Local).date_naive();
    let today = chrono::Local::now().date_naive();
    let days = (today - local_date).num_days();
    if days <= 0 {
        "今天看过".to_string()
    } else if days == 1 {
        "昨天看过".to_string()
    } else if days < 30 {
        format!("{days}天前看过")
    } else {
        local_date.format("%Y-%m-%d").to_string()
    }
}

/// 组装可见并按偏好排序后的服务器列表
fn sorted_visible_servers(view: &BeaverAppView) -> Vec<ServerConfig> {
    let show_private = view.app_settings.server_show_private;
    let mut list: Vec<ServerConfig> = view
        .servers
        .iter()
        .filter(|s| show_private || !view.app_settings.extra_for_server(&s.id).is_private)
        .cloned()
        .collect();

    match view.app_settings.server_list_sort {
        ServerListSort::Default => {
            list.sort_by_key(|s| s.sort_order);
        }
        ServerListSort::Name => {
            list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        }
        ServerListSort::LastWatched => {
            list.sort_by(|a, b| {
                let ta = view.server_last_watched.get(&a.id).map(String::as_str).unwrap_or("");
                let tb = view.server_last_watched.get(&b.id).map(String::as_str).unwrap_or("");
                tb.cmp(ta).then_with(|| a.sort_order.cmp(&b.sort_order))
            });
        }
    }
    list
}

/// 渲染锚定于顶栏「服务器」胶囊正下方的悬浮面板 + 右侧齿轮菜单 + 单服 `...` 操作菜单
/// 返回 `(offset_y, element)` 供顶栏 `anchored()` 驱动从上往下展开动画
pub fn render_server_popover(
    view: &BeaverAppView,
    _window: &mut Window,
    cx: &mut Context<BeaverAppView>,
) -> Option<(f32, AnyElement)> {
    if !view.server_menu_open {
        return None;
    }
    let now = Instant::now();
    let main_anim = view.dropdown_motion.sample("server:main", now);
    let offset_y = main_anim.map(|(p, _)| 8.0 - 10.0 * (1.0 - p)).unwrap_or(8.0);

    let visible_servers = sorted_visible_servers(view);
    let list_mode = view.app_settings.server_list_mode;
    let show_username = view.app_settings.server_show_username;
    let show_last_watched = view.app_settings.server_show_last_watched;
    let show_media_count = view.app_settings.server_show_media_count;
    let show_private = view.app_settings.server_show_private;
    let cur_sort = view.app_settings.server_list_sort;
    let gear_open = view.server_gear_menu_open;
    let gear_sub = view.server_gear_sub_open;

    // 主面板：服务器列表 + 右上齿轮 + 底部「+ 添加服务器」
    let mut panel_list = v_flex().w_full().gap_2();
    if visible_servers.is_empty() {
        let hint = if view.servers.is_empty() {
            "尚未添加媒体服务器，点击下方按钮开始添加。"
        } else {
            "当前筛选下没有可见服务器，可在右上角设置中开启「显示私密服务器」。"
        };
        panel_list = panel_list.child(
            div()
                .w_full()
                .px_3()
                .py_4()
                .rounded_xl()
                .bg(rgba(0xFFFF_FF08))
                .text_xs()
                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                .text_center()
                .child(hint),
        );
    } else {
        for srv in &visible_servers {
            let sid_click = srv.id.clone();
            let sid_more = srv.id.clone();
            let is_selected = view.selected_server_id.as_deref() == Some(srv.id.as_str());
            let is_menu_active = view.server_action_menu_id.as_deref() == Some(srv.id.as_str());
            let extra = view.app_settings.extra_for_server(&srv.id);

            let mut meta_parts: Vec<String> = Vec::new();
            if show_last_watched {
                if let Some(ts) = view.server_last_watched.get(&srv.id) {
                    meta_parts.push(format_relative_watch_date(ts));
                } else {
                    meta_parts.push("暂无观看记录".to_string());
                }
            }
            if show_username && !srv.username.trim().is_empty() {
                meta_parts.push(srv.username.clone());
            }
            if show_media_count {
                if let Some(&(lib_cnt, item_cnt)) = view.server_media_counts.get(&srv.id) {
                    if item_cnt > 0 {
                        meta_parts.push(format!("{lib_cnt} 库 · {item_cnt} 项"));
                    } else {
                        meta_parts.push(format!("{lib_cnt} 个媒体库"));
                    }
                } else {
                    meta_parts.push(format!("{} 条线路", srv.routes.len()));
                }
            }
            if !srv.enabled {
                meta_parts.push("已停用".to_string());
            }
            let subtitle = meta_parts.join(" · ");

            let is_compact = list_mode == ServerListMode::Compact;
            let logo_size = if is_compact { 26.0 } else { 36.0 };

            let mut card = h_flex()
                .id(ElementId::Name(format!("sp-srv-{}", srv.id).into()))
                .w_full()
                .px(if is_compact { px(10.) } else { px(14.) })
                .py(if is_compact { px(8.) } else { px(12.) })
                .gap_3()
                .rounded(px(14.))
                .items_center()
                .justify_between()
                .cursor_pointer()
                .border_1()
                .border_color(if is_selected {
                    rgba(0xFFFF_FF30)
                } else {
                    rgba(0xFFFF_FF12)
                })
                .bg(if is_selected || is_menu_active {
                    rgba(POPOVER_CARD_ACTIVE_RGBA)
                } else {
                    rgba(POPOVER_CARD_RGBA)
                })
                .hover(|s| s.bg(rgba(0x3B40_4BFF)))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_3()
                        .items_center()
                        .child(
                            img(provider_logo_image(Some(srv.kind)))
                                .w(px(logo_size))
                                .h(px(logo_size))
                                .rounded(px(8.))
                                .flex_shrink_0()
                                .object_fit(ObjectFit::Contain),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    h_flex()
                                        .gap_1p5()
                                        .items_center()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_sm()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if srv.enabled {
                                                    rgba(GTV_TEXT_PRIMARY_RGBA)
                                                } else {
                                                    rgba(GTV_TEXT_SECONDARY_RGBA)
                                                })
                                                .child(srv.name.clone()),
                                        )
                                        .when(extra.is_private, |d| {
                                            d.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .text_xs()
                                                    .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                                                    .child(IconName::Shield),
                                            )
                                        }),
                                )
                                .when(!is_compact && !subtitle.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_xs()
                                            .text_color(rgba(0xB0B6_C2CC))
                                            .child(subtitle),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .id(ElementId::Name(format!("sp-more-{}", srv.id).into()))
                        .w(px(30.))
                        .h(px(30.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .text_color(if is_menu_active {
                            rgba(GTV_TEXT_PRIMARY_RGBA)
                        } else {
                            rgba(0xD0D5_DDCC)
                        })
                        .bg(if is_menu_active {
                            rgba(0xFFFF_FF20)
                        } else {
                            rgba(0x0000_0000)
                        })
                        .hover(|s| s.bg(rgba(0xFFFF_FF24)))
                        .occlude()
                        .child(IconName::Ellipsis)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.server_gear_menu_open = false;
                            this.server_gear_sub_open = None;
                            this.dropdown_motion.clear_prefix("server:gear");
                            if this.server_action_menu_id.as_deref() == Some(sid_more.as_str()) {
                                this.dropdown_motion
                                    .clear(&format!("server:action:{sid_more}"));
                                this.server_action_menu_id = None;
                            } else {
                                this.dropdown_motion.clear_prefix("server:action:");
                                this.dropdown_motion
                                    .trigger(format!("server:action:{sid_more}"), Instant::now());
                                this.server_action_menu_id = Some(sid_more.clone());
                            }
                            cx.notify();
                        })),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.selected_server_id = Some(sid_click.clone());
                    this.close_server_menus();
                    if matches!(this.route, AppRoute::Search) {
                        this.refresh_home(cx);
                        if !this.search_aggregate {
                            this.run_search_now(cx);
                        } else {
                            cx.notify();
                        }
                    } else {
                        this.navigate(AppRoute::Home, cx);
                        this.ensure_home_loaded(cx);
                    }
                }));

            if !srv.enabled {
                card = card.opacity(0.68);
            }
            panel_list = panel_list.child(card);
        }
    }

    let row_est_h = if list_mode == ServerListMode::Compact {
        48.0
    } else {
        66.0
    };
    let main_est_h = (132.0 + (visible_servers.len().clamp(1, 5) as f32) * row_est_h)
        .clamp(180.0, 480.0);

    let mut main_panel = v_flex()
        .id("srv-main-popover")
        .w(px(340.))
        .p(px(16.))
        .gap_3()
        .rounded(px(18.))
        .overflow_hidden()
        .flex_shrink_0()
        .bg(rgba(POPOVER_BG_RGBA))
        .border_1()
        .border_color(rgba(0xFFFF_FF1E))
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        // 顶栏标题 + 右上角齿轮设置图标
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .px_1()
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                        .child("服务器"),
                )
                .child(
                    div()
                        .id("sp-gear-btn")
                        .w(px(32.))
                        .h(px(32.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_1()
                        .border_color(if gear_open {
                            rgba(0xFFFF_FF48)
                        } else {
                            rgba(0xFFFF_FF1C)
                        })
                        .bg(if gear_open {
                            rgba(0xFFFF_FF24)
                        } else {
                            rgba(0xFFFF_FF0E)
                        })
                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xFFFF_FF24)))
                        .child(IconName::Settings)
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.dropdown_motion.clear_prefix("server:action:");
                            this.server_action_menu_id = None;
                            this.server_gear_menu_open = !this.server_gear_menu_open;
                            if this.server_gear_menu_open {
                                this.dropdown_motion.trigger("server:gear", Instant::now());
                            } else {
                                this.server_gear_sub_open = None;
                                this.dropdown_motion.clear_prefix("server:gear");
                            }
                            cx.notify();
                        })),
                ),
        )
        // 服务器列表容器（超出高度自动滚动）
        .child(
            v_flex()
                .id("sp-list-scroll")
                .w_full()
                .max_h(px(320.))
                .overflow_y_scroll()
                .child(panel_list),
        )
        // 底部全宽胶囊按钮：+ 添加服务器
        .child(
            h_flex()
                .id("sp-add-btn")
                .w_full()
                .h(px(40.))
                .rounded_full()
                .bg(rgba(0xFFFF_FF0E))
                .border_1()
                .border_color(rgba(0xFFFF_FF24))
                .items_center()
                .justify_center()
                .gap_2()
                .cursor_pointer()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                .hover(|s| s.bg(rgba(0xFFFF_FF1C)).border_color(rgba(0xFFFF_FF40)))
                .child(IconName::Plus)
                .child("添加服务器")
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_add_server_modal(window, cx);
                })),
        );

    if let Some((p, alpha)) = main_anim {
        main_panel = main_panel
            .max_h(px((main_est_h * (0.14 + 0.86 * p)).max(28.0)))
            .opacity(alpha);
    }

    // 齿轮设置悬浮菜单（展开于主面板右侧）
    let gear_menu = if gear_open {
        let gear_anim = view.dropdown_motion.sample("server:gear", now);
        let gear_mt = gear_anim
            .map(|(p, _)| 4.0 - 8.0 * (1.0 - p))
            .unwrap_or(4.0);
        let sub_sort_extra = if gear_sub == Some("sort") {
            ServerListSort::ALL.len() as f32 * 34.0 + 8.0
        } else {
            0.0
        };
        let sub_mode_extra = if gear_sub == Some("mode") {
            ServerListMode::ALL.len() as f32 * 34.0 + 8.0
        } else {
            0.0
        };
        let gear_est_h = 250.0 + sub_sort_extra + sub_mode_extra;

        let mut gm = v_flex()
            .id("sp-gear-menu")
            .mt(px(gear_mt))
            .w(px(236.))
            .p(px(6.))
            .gap_0p5()
            .rounded(px(16.))
            .overflow_hidden()
            .flex_shrink_0()
            .bg(rgba(MENU_BG_RGBA))
            .border_1()
            .border_color(rgba(0xFFFF_FF20))
            .shadow_lg()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(menu_row(
                "gm-sort",
                IconName::ArrowUpDown,
                "排序方式",
                Some(cur_sort.display_name().to_string()),
                if gear_sub == Some("sort") {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                },
                false,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                if this.server_gear_sub_open == Some("sort") {
                    this.server_gear_sub_open = None;
                    this.dropdown_motion.clear("server:gear_sub:sort");
                } else {
                    this.server_gear_sub_open = Some("sort");
                    this.dropdown_motion
                        .trigger("server:gear_sub:sort", Instant::now());
                }
                cx.notify();
            })));

        if gear_sub == Some("sort") {
            let mut sub_wrap = v_flex().w_full().gap_0p5().overflow_hidden();
            for &s in ServerListSort::ALL {
                let active = cur_sort == s;
                sub_wrap = sub_wrap.child(
                    menu_sub_item(
                        ElementId::Name(format!("gm-sort-{s:?}").into()),
                        s.display_name(),
                        active,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.app_settings.server_list_sort = s;
                        this.server_gear_sub_open = None;
                        this.dropdown_motion.clear("server:gear_sub:sort");
                        this.save_app_settings(None, cx);
                    })),
                );
            }
            if let Some((p, alpha)) = view.dropdown_motion.sample("server:gear_sub:sort", now) {
                let est = ServerListSort::ALL.len() as f32 * 34.0 + 8.0;
                sub_wrap = sub_wrap
                    .max_h(px((est * (0.14 + 0.86 * p)).max(16.0)))
                    .opacity(alpha);
            }
            gm = gm.child(sub_wrap);
        }

        gm = gm
            .child(
                menu_check_row("gm-show-user", IconName::Eye, "显示用户名", show_username)
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.app_settings.server_show_username =
                            !this.app_settings.server_show_username;
                        this.save_app_settings(None, cx);
                    })),
            )
            .child(
                menu_check_row(
                    "gm-show-last",
                    IconName::Clock,
                    "显示上次观看日期",
                    show_last_watched,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.app_settings.server_show_last_watched =
                        !this.app_settings.server_show_last_watched;
                    this.save_app_settings(None, cx);
                })),
            )
            .child(
                menu_check_row(
                    "gm-show-cnt",
                    IconName::Library,
                    "显示媒体数量",
                    show_media_count,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.app_settings.server_show_media_count =
                        !this.app_settings.server_show_media_count;
                    this.save_app_settings(None, cx);
                })),
            )
            .child(menu_divider())
            .child(
                menu_check_row(
                    "gm-show-priv",
                    IconName::Shield,
                    "显示私密服务器",
                    show_private,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.app_settings.server_show_private =
                        !this.app_settings.server_show_private;
                    this.save_app_settings(None, cx);
                })),
            )
            .child(menu_divider())
            .child(
                menu_row(
                    "gm-mode",
                    IconName::LayoutList,
                    "服务器列表模式",
                    Some(list_mode.display_name().to_string()),
                    if gear_sub == Some("mode") {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    },
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    if this.server_gear_sub_open == Some("mode") {
                        this.server_gear_sub_open = None;
                        this.dropdown_motion.clear("server:gear_sub:mode");
                    } else {
                        this.server_gear_sub_open = Some("mode");
                        this.dropdown_motion
                            .trigger("server:gear_sub:mode", Instant::now());
                    }
                    cx.notify();
                })),
            );

        if gear_sub == Some("mode") {
            let mut sub_wrap = v_flex().w_full().gap_0p5().overflow_hidden();
            for &m in ServerListMode::ALL {
                let active = list_mode == m;
                sub_wrap = sub_wrap.child(
                    menu_sub_item(
                        ElementId::Name(format!("gm-mode-{m:?}").into()),
                        m.display_name(),
                        active,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.app_settings.server_list_mode = m;
                        this.server_gear_sub_open = None;
                        this.dropdown_motion.clear("server:gear_sub:mode");
                        this.save_app_settings(None, cx);
                    })),
                );
            }
            if let Some((p, alpha)) = view.dropdown_motion.sample("server:gear_sub:mode", now) {
                let est = ServerListMode::ALL.len() as f32 * 34.0 + 8.0;
                sub_wrap = sub_wrap
                    .max_h(px((est * (0.14 + 0.86 * p)).max(16.0)))
                    .opacity(alpha);
            }
            gm = gm.child(sub_wrap);
        }

        if let Some((p, alpha)) = gear_anim {
            gm = gm
                .max_h(px((gear_est_h * (0.14 + 0.86 * p)).max(28.0)))
                .opacity(alpha);
        }

        Some(gm.into_any_element())
    } else {
        None
    };

    // 单服 `...` 操作菜单悬浮窗（展开于主面板右侧）
    let action_menu = view.server_action_menu_id.as_ref().and_then(|sid| {
        let srv = view.servers.iter().find(|s| s.id == *sid)?;
        let extra = view.app_settings.extra_for_server(sid);
        let is_enabled = srv.enabled;
        let is_priv = extra.is_private;
        let strm_direct = extra.strm_direct_play;
        let disable_preload = extra.disable_preload;

        let action_anim = view
            .dropdown_motion
            .sample(&format!("server:action:{sid}"), now);
        let action_mt = action_anim
            .map(|(p, _)| 48.0 - 10.0 * (1.0 - p))
            .unwrap_or(48.0);

        let sid_routes = sid.clone();
        let sid_rename = sid.clone();
        let sid_priv = sid.clone();
        let sid_home = sid.clone();
        let sid_stats = sid.clone();
        let sid_history = sid.clone();
        let sid_strm = sid.clone();
        let sid_preload = sid.clone();
        let sid_toggle = sid.clone();
        let sid_pwd = sid.clone();
        let sid_edit = sid.clone();
        let sid_del = sid.clone();

        let mut am = v_flex()
            .id("sp-action-menu")
            .mt(px(action_mt))
            .w(px(222.))
            .p(px(6.))
            .gap_0p5()
            .rounded(px(16.))
            .overflow_hidden()
            .flex_shrink_0()
            .bg(rgba(MENU_BG_RGBA))
            .border_1()
            .border_color(rgba(0xFFFF_FF20))
            .shadow_lg()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
                // 组 1：线路 / 备注 / 私密
                .child(
                    menu_simple_row("am-routes", IconName::Route, "服务器线路", false).on_click(
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_routes_modal(sid_routes.clone(), window, cx);
                        }),
                    ),
                )
                .child(
                    menu_simple_row("am-rename", IconName::Pencil, "修改备注", false).on_click(
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_rename_server_modal(sid_rename.clone(), window, cx);
                        }),
                    ),
                )
                .child(
                    menu_simple_row(
                        "am-private",
                        if is_priv {
                            IconName::ShieldOff
                        } else {
                            IconName::Shield
                        },
                        if is_priv { "取消私密" } else { "设为私密" },
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let next = !this.app_settings.extra_for_server(&sid_priv).is_private;
                        this.app_settings.extra_for_server_mut(&sid_priv).is_private = next;
                        this.server_action_menu_id = None;
                        this.save_app_settings(
                            Some(if next {
                                "已设为私密服务器"
                            } else {
                                "已取消私密状态"
                            }),
                            cx,
                        );
                    })),
                )
                .child(menu_divider())
                // 组 2：媒体库 / 统计 / 历史
                .child(
                    menu_simple_row("am-lib", IconName::Library, "媒体库", false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.selected_server_id = Some(sid_home.clone());
                            this.close_server_menus();
                            this.navigate(AppRoute::Home, cx);
                            this.ensure_home_loaded(cx);
                        }),
                    ),
                )
                .child(
                    menu_simple_row("am-stats", IconName::Info, "媒体库统计", false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_stats_modal(sid_stats.clone(), cx);
                        }),
                    ),
                )
                .child(
                    menu_simple_row("am-history", IconName::Clock, "观看历史", false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_history_modal(sid_history.clone(), cx);
                        }),
                    ),
                )
                .child(menu_divider())
                // 组 3：播放开关 / 启停
                .child(
                    menu_check_row("am-strm", IconName::Link, "strm直链播放", strm_direct)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let next = !this
                                .app_settings
                                .extra_for_server(&sid_strm)
                                .strm_direct_play;
                            this.app_settings
                                .extra_for_server_mut(&sid_strm)
                                .strm_direct_play = next;
                            this.save_app_settings(None, cx);
                        })),
                )
                .child(
                    menu_check_row(
                        "am-preload",
                        IconName::ZapOff,
                        "禁用预加载",
                        disable_preload,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let next = !this
                            .app_settings
                            .extra_for_server(&sid_preload)
                            .disable_preload;
                        this.app_settings
                            .extra_for_server_mut(&sid_preload)
                            .disable_preload = next;
                        this.save_app_settings(None, cx);
                    })),
                )
                .child(
                    menu_simple_row(
                        "am-toggle",
                        if is_enabled {
                            IconName::PowerOff
                        } else {
                            IconName::Power
                        },
                        if is_enabled { "停用服务器" } else { "启用服务器" },
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let next = !is_enabled;
                        let _ = this
                            .services
                            .server_store
                            .set_server_enabled(&sid_toggle, next);
                        this.server_action_menu_id = None;
                        this.show_toast(if next {
                            "已启用该服务器"
                        } else {
                            "已停用该服务器"
                        });
                        this.reload_servers_and_home(cx);
                    })),
                )
                .child(menu_divider())
                // 组 4：修改密码 / 编辑
                .child(
                    menu_simple_row("am-pwd", IconName::KeyRound, "修改密码", false).on_click(
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_change_password_modal(sid_pwd.clone(), window, cx);
                        }),
                    ),
                )
                .child(
                    menu_simple_row("am-edit", IconName::PenLine, "编辑", false).on_click(
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_edit_server_modal(sid_edit.clone(), window, cx);
                        }),
                    ),
                )
                .child(menu_divider())
                // 组 5：删除
                .child(
                    menu_simple_row("am-del", IconName::Trash, "删除", true).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_delete_server_modal(sid_del.clone(), cx);
                        },
                    )),
                );

        if let Some((p, alpha)) = action_anim {
            am = am
                .max_h(px((456.0 * (0.14 + 0.86 * p)).max(28.0)))
                .opacity(alpha);
        }
        Some(am.into_any_element())
    });

    // 锚定容器：点击面板外部自动关闭（点击面板内部已 stop_propagation）
    let root = h_flex()
        .id("srv-popover-layer")
        .items_start()
        .gap_2()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.close_server_menus();
                cx.notify();
            }),
        )
        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
            if this.server_menu_open {
                this.close_server_menus();
                this.server_menu_closed_at = Some(Instant::now());
                cx.notify();
            }
        }))
        .child(main_panel)
        .children(gear_menu)
        .children(action_menu);

    Some((offset_y, root.into_any_element()))
}

/// 渲染主页居中的服务器管理模态弹窗
pub fn render_server_modal(
    view: &BeaverAppView,
    _window: &mut Window,
    cx: &mut Context<BeaverAppView>,
) -> Option<AnyElement> {
    let modal = view.active_server_modal.clone()?;

    let (title, width_px, body) = match modal {
        ServerModal::Add => ("添加服务器", 500.0, render_add_or_edit_body(view, None, cx)),
        ServerModal::Edit(sid) => {
            ("编辑服务器", 500.0, render_add_or_edit_body(view, Some(sid), cx))
        }
        ServerModal::Rename(sid) => ("修改服务器备注", 420.0, render_rename_body(view, sid, cx)),
        ServerModal::ChangePassword(sid) => (
            "修改密码 / 更新凭证",
            440.0,
            render_change_password_body(view, sid, cx),
        ),
        ServerModal::Routes(sid) => (
            "服务器线路与代理分流",
            620.0,
            render_routes_body(view, sid, cx),
        ),
        ServerModal::Stats(sid) => ("媒体库统计", 460.0, render_stats_body(view, sid, cx)),
        ServerModal::History(sid) => ("观看历史", 540.0, render_history_body(view, sid, cx)),
        ServerModal::ConfirmDelete(sid) => {
            ("删除服务器", 420.0, render_confirm_delete_body(view, sid, cx))
        }
    };

    let card = v_flex()
        .id("srv-modal-card")
        .w(px(width_px))
        .max_w(relative(0.92))
        .max_h(relative(0.86))
        .p(px(24.))
        .gap_4()
        .rounded(px(20.))
        .bg(rgba(MODAL_BG_RGBA))
        .border_1()
        .border_color(rgba(0xFFFF_FF20))
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                        .child(title),
                )
                .child(
                    div()
                        .id("srv-modal-close")
                        .w(px(32.))
                        .h(px(32.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                        .hover(|s| s.bg(rgba(0xFFFF_FF18)).text_color(rgba(GTV_TEXT_PRIMARY_RGBA)))
                        .child(IconName::X)
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.active_server_modal = None;
                            this.srv_status_msg = None;
                            cx.notify();
                        })),
                ),
        )
        .child(
            v_flex()
                .id("srv-modal-scroll")
                .w_full()
                .overflow_y_scroll()
                .gap_3()
                .child(body),
        );

    let backdrop = div()
        .id("srv-modal-backdrop")
        .absolute()
        .inset_0()
        .bg(rgba(0x0000_0099))
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.active_server_modal = None;
                this.srv_status_msg = None;
                cx.notify();
            }),
        )
        .child(card);

    Some(backdrop.into_any_element())
}

// ─────────────────────────────────────────────────────────────────────────────
// 弹窗内容构建器
// ─────────────────────────────────────────────────────────────────────────────

fn render_add_or_edit_body(
    view: &BeaverAppView,
    edit_id: Option<String>,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    let is_edit = edit_id.is_some();
    let mut kind_row = h_flex().w_full().gap_2p5();
    for &kind in ProviderKind::ALL {
        let active = view.srv_form_kind == kind;
        kind_row = kind_row.child(
            h_flex()
                .id(ElementId::Name(format!("sm-kind-{}", kind.as_str()).into()))
                .flex_1()
                .h(px(40.))
                .px_3()
                .gap_2()
                .rounded_full()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .border_1()
                .border_color(if active {
                    rgba(GTV_PILL_WHITE_RGBA)
                } else {
                    rgba(0xFFFF_FF14)
                })
                .bg(if active {
                    rgba(GTV_PILL_WHITE_RGBA)
                } else {
                    rgba(0x2B2F_37CC)
                })
                .text_sm()
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if active {
                    rgba(GTV_INK_DARK_RGBA)
                } else {
                    rgba(GTV_TEXT_PRIMARY_RGBA)
                })
                .hover(|s| {
                    if active {
                        s.bg(rgba(0xFFFF_FFFF))
                    } else {
                        s.bg(rgba(0x363B_45E6))
                    }
                })
                .child(
                    img(provider_logo_image(Some(kind)))
                        .w(px(20.))
                        .h(px(20.))
                        .rounded(px(5.))
                        .flex_shrink_0()
                        .object_fit(ObjectFit::Contain),
                )
                .child(kind.display_name())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.srv_form_kind = kind;
                    cx.notify();
                })),
        );
    }

    let mut proxy_row = h_flex().gap_2().flex_wrap();
    for &pm in ProxyMode::ALL {
        proxy_row = proxy_row.child(
            chip_button(
                ElementId::Name(format!("sm-proxy-{}", pm.as_str()).into()),
                pm.display_name(),
                view.srv_form_proxy == pm,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.srv_form_proxy = pm;
                cx.notify();
            })),
        );
    }

    let edit_id_submit = edit_id.clone();
    v_flex()
        .w_full()
        .gap_3p5()
        .child(kind_row)
        .child(
            v_flex()
                .gap_1p5()
                .child(
                    Label::new("显示名称")
                        .text_xs()
                        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA)),
                )
                .child(Input::new(&view.srv_name_input)),
        )
        .child(
            v_flex()
                .gap_1p5()
                .child(
                    Label::new("服务器地址")
                        .text_xs()
                        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA)),
                )
                .child(Input::new(&view.srv_url_input)),
        )
        .child(
            h_flex()
                .w_full()
                .gap_3()
                .child(
                    v_flex()
                        .w(px(156.))
                        .flex_shrink_0()
                        .gap_1p5()
                        .child(
                            Label::new("端口")
                                .text_xs()
                                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA)),
                        )
                        .child(Input::new(&view.srv_port_input)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1p5()
                        .child(
                            Label::new("路径")
                                .text_xs()
                                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA)),
                        )
                        .child(Input::new(&view.srv_path_input)),
                ),
        )
        .child(
            v_flex()
                .gap_1p5()
                .child(
                    Label::new("用户名")
                        .text_xs()
                        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA)),
                )
                .child(Input::new(&view.srv_user_input)),
        )
        .child(
            v_flex()
                .gap_1p5()
                .child(
                    Label::new(if is_edit {
                        "新密码（留空保持不变）"
                    } else {
                        "密码"
                    })
                    .text_xs()
                    .text_color(rgba(GTV_TEXT_SECONDARY_RGBA)),
                )
                .child(Input::new(&view.srv_pass_input).mask_toggle()),
        )
        .child(
            v_flex()
                .gap_1p5()
                .child(
                    Label::new("代理策略")
                        .text_xs()
                        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA)),
                )
                .child(proxy_row)
                .when(view.srv_form_proxy == ProxyMode::Custom, |d| {
                    d.child(Input::new(&view.srv_proxy_input))
                }),
        )
        .when_some(view.srv_status_msg.clone(), |d, msg| {
            d.child(
                div()
                    .px_3()
                    .py_2()
                    .rounded_xl()
                    .bg(rgba(0xFFFF_FF0C))
                    .text_xs()
                    .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                    .child(msg),
            )
        })
        .child(
            h_flex()
                .pt_1()
                .gap_2p5()
                .justify_end()
                .child(
                    gtv_secondary_pill_btn("sm-cancel", IconName::X, "取消").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.active_server_modal = None;
                            this.srv_status_msg = None;
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    gtv_primary_pill_btn(
                        "sm-submit",
                        IconName::Check,
                        if view.srv_connecting {
                            "正在连接..."
                        } else if is_edit {
                            "保存修改"
                        } else {
                            "登录"
                        },
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(ref sid) = edit_id_submit {
                            this.save_edited_server(sid.clone(), cx);
                        } else {
                            this.connect_and_save_server(cx);
                        }
                    })),
                ),
        )
        .into_any_element()
}

fn render_rename_body(
    view: &BeaverAppView,
    sid: String,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    v_flex()
        .w_full()
        .gap_4()
        .child(
            v_flex()
                .gap_1p5()
                .child(
                    Label::new("新的显示备注名称")
                        .text_xs()
                        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA)),
                )
                .child(Input::new(&view.srv_name_input)),
        )
        .child(
            h_flex()
                .gap_2p5()
                .justify_end()
                .child(
                    gtv_secondary_pill_btn("rn-cancel", IconName::X, "取消").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.active_server_modal = None;
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    gtv_primary_pill_btn("rn-save", IconName::Check, "保存").on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.save_server_rename(sid.clone(), cx);
                        }),
                    ),
                ),
        )
        .into_any_element()
}

fn render_change_password_body(
    view: &BeaverAppView,
    sid: String,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    v_flex()
        .w_full()
        .gap_3p5()
        .child(
            div()
                .text_xs()
                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                .child("重新验证账号凭证并更新本地加密令牌"),
        )
        .child(
            v_flex()
                .gap_1p5()
                .child(
                    Label::new("用户名（API Key 可留空）")
                        .text_xs()
                        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA)),
                )
                .child(Input::new(&view.srv_user_input)),
        )
        .child(
            v_flex()
                .gap_1p5()
                .child(
                    Label::new("新密码或 API Key")
                        .text_xs()
                        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA)),
                )
                .child(Input::new(&view.srv_pass_input).mask_toggle()),
        )
        .when_some(view.srv_status_msg.clone(), |d, msg| {
            d.child(
                div()
                    .px_3()
                    .py_2()
                    .rounded_xl()
                    .bg(rgba(0xFFFF_FF0C))
                    .text_xs()
                    .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                    .child(msg),
            )
        })
        .child(
            h_flex()
                .pt_1()
                .gap_2p5()
                .justify_end()
                .child(
                    gtv_secondary_pill_btn("pw-cancel", IconName::X, "取消").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.active_server_modal = None;
                            this.srv_status_msg = None;
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    gtv_primary_pill_btn(
                        "pw-save",
                        IconName::Check,
                        if view.srv_connecting {
                            "正在验证..."
                        } else {
                            "验证并更新"
                        },
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.save_server_password(sid.clone(), cx);
                    })),
                ),
        )
        .into_any_element()
}

fn render_routes_body(
    view: &BeaverAppView,
    sid: String,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    let Some(srv) = view.servers.iter().find(|s| s.id == sid) else {
        return div()
            .text_xs()
            .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
            .child("未找到该服务器")
            .into_any_element();
    };

    let is_editing_proxy = view.editing_proxy_server_id.as_deref() == Some(srv.id.as_str());
    let existing_custom_proxy = srv.custom_proxy_url.clone().unwrap_or_default();

    let mut proxy_row = h_flex().gap_2().items_center().flex_wrap().child(
        div()
            .text_xs()
            .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
            .child("代理分流："),
    );
    for &pm in ProxyMode::ALL {
        let sid_pm = srv.id.clone();
        let active = if pm == ProxyMode::Custom {
            is_editing_proxy || srv.proxy_mode == ProxyMode::Custom
        } else {
            !is_editing_proxy && srv.proxy_mode == pm
        };
        let prefill = existing_custom_proxy.clone();
        proxy_row = proxy_row.child(
            chip_button(
                ElementId::Name(format!("rm-pm-{}", pm.as_str()).into()),
                pm.display_name(),
                active,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if pm == ProxyMode::Custom {
                    this.editing_proxy_server_id = Some(sid_pm.clone());
                    this.edit_proxy_input.update(cx, |state, cx| {
                        state.set_value(&prefill, window, cx);
                    });
                    cx.notify();
                } else {
                    this.editing_proxy_server_id = None;
                    let _ = this
                        .services
                        .server_store
                        .update_server_proxy(&sid_pm, pm, None);
                    this.show_toast(format!("已切换代理为「{}」", pm.display_name()));
                    this.reload_servers_and_home(cx);
                }
            })),
        );
    }

    let sid_save_proxy = srv.id.clone();
    let custom_proxy_editor = is_editing_proxy.then(|| {
        h_flex()
            .w_full()
            .gap_2()
            .items_center()
            .child(div().flex_1().child(Input::new(&view.edit_proxy_input)))
            .child(
                Button::new("rm-px-save")
                    .label("保存代理")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let url = this.edit_proxy_input.read(cx).value().to_string();
                        if url.trim().is_empty() {
                            this.show_toast("请填写自定义代理地址");
                            cx.notify();
                            return;
                        }
                        let _ = this.services.server_store.update_server_proxy(
                            &sid_save_proxy,
                            ProxyMode::Custom,
                            Some(url),
                        );
                        this.editing_proxy_server_id = None;
                        this.show_toast("已保存自定义代理地址");
                        this.reload_servers_and_home(cx);
                    })),
            )
            .child(
                Button::new("rm-px-cancel")
                    .label("取消")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.editing_proxy_server_id = None;
                        cx.notify();
                    })),
            )
    });

    let mut routes_el = v_flex().w_full().gap_2();
    for rt in &srv.routes {
        let rt_id_act = rt.id.clone();
        let rt_id_del = rt.id.clone();
        let sid_act = srv.id.clone();
        let latency_str = match rt.last_latency_ms {
            Some(ms) => format!("{ms} ms"),
            None => "未测速".into(),
        };
        routes_el = routes_el.child(
            h_flex()
                .w_full()
                .px_3p5()
                .py_2p5()
                .rounded_xl()
                .bg(rgba(GTV_SURFACE_ALT_RGBA))
                .border_1()
                .border_color(if rt.is_active {
                    rgba(0xF1F3_F466)
                } else {
                    rgba(0xFFFF_FF12)
                })
                .justify_between()
                .items_center()
                .gap_3()
                .child(
                    v_flex()
                        .min_w_0()
                        .flex_1()
                        .gap_0p5()
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                                        .child(rt.label.clone()),
                                )
                                .child(
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .rounded_full()
                                        .bg(rgba(0xFFFF_FF14))
                                        .text_xs()
                                        .text_color(rgba(0x81C9_95FF))
                                        .child(latency_str),
                                )
                                .when(rt.is_active, |d| {
                                    d.child(
                                        div()
                                            .px_2()
                                            .py_0p5()
                                            .rounded_full()
                                            .bg(rgba(GTV_PILL_WHITE_RGBA))
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgba(GTV_INK_DARK_RGBA))
                                            .child("主用"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .text_xs()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                                .child(rt.base_url.clone()),
                        ),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .flex_shrink_0()
                        .when(!rt.is_active, |d| {
                            d.child(
                                Button::new(ElementId::Name(format!("rm-act-{rt_id_act}").into()))
                                    .label("设为主用")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let _ = this
                                            .services
                                            .server_store
                                            .set_active_route(&sid_act, &rt_id_act);
                                        this.reload_servers_and_home(cx);
                                    })),
                            )
                        })
                        .when(srv.routes.len() > 1, |d| {
                            d.child(
                                Button::new(ElementId::Name(format!("rm-del-{rt_id_del}").into()))
                                    .danger()
                                    .label("移除")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let _ = this
                                            .services
                                            .server_store
                                            .delete_route(&rt_id_del);
                                        this.reload_servers_and_home(cx);
                                    })),
                            )
                        }),
                ),
        );
    }

    let sid_ping = srv.id.clone();
    let sid_add = srv.id.clone();
    v_flex()
        .w_full()
        .gap_3p5()
        .child(
            h_flex()
                .w_full()
                .justify_between()
                .items_center()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            img(provider_logo_image(Some(srv.kind)))
                                .w(px(22.))
                                .h(px(22.))
                                .rounded(px(5.))
                                .object_fit(ObjectFit::Contain),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                                .child(srv.name.clone()),
                        ),
                )
                .child(
                    gtv_secondary_pill_btn("rm-ping", IconName::RefreshCw, "并发测速").on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.test_server_routes(&sid_ping, cx);
                        }),
                    ),
                ),
        )
        .child(proxy_row)
        .children(custom_proxy_editor)
        .child(routes_el)
        .child(
            h_flex()
                .gap_2()
                .pt_1()
                .child(div().w(px(140.)).child(Input::new(&view.route_label_input)))
                .child(div().flex_1().child(Input::new(&view.route_url_input)))
                .child(
                    Button::new("rm-add-route")
                        .label("+ 添加线路")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let label = this.route_label_input.read(cx).value().to_string();
                            let url = this.route_url_input.read(cx).value().to_string();
                            if !url.trim().is_empty() {
                                let rt = ServerRoute {
                                    id: Uuid::new_v4().to_string(),
                                    server_id: sid_add.clone(),
                                    label: if label.trim().is_empty() {
                                        "备用线路".into()
                                    } else {
                                        label.trim().to_string()
                                    },
                                    base_url: url,
                                    priority: 10,
                                    last_latency_ms: None,
                                    is_active: false,
                                };
                                let _ = this.services.server_store.upsert_route(&rt);
                                this.route_label_input.update(cx, |s, cx| {
                                    s.set_value("", window, cx);
                                });
                                this.route_url_input.update(cx, |s, cx| {
                                    s.set_value("", window, cx);
                                });
                                this.show_toast("已添加备用线路");
                                this.reload_servers_and_home(cx);
                            }
                        })),
                ),
        )
        .into_any_element()
}

fn render_stats_body(
    view: &BeaverAppView,
    sid: String,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    let Some(srv) = view.servers.iter().find(|s| s.id == sid) else {
        return div()
            .text_xs()
            .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
            .child("未找到该服务器")
            .into_any_element();
    };

    let active_url = srv
        .active_route()
        .map(|r| r.base_url.clone())
        .unwrap_or_else(|| "未配置".into());
    let latency_text = srv
        .active_route()
        .and_then(|r| r.last_latency_ms)
        .map(|ms| format!("{ms} ms"))
        .unwrap_or_else(|| "未测速".into());
    let last_watched_text = view
        .server_last_watched
        .get(&sid)
        .map(|ts| format_relative_watch_date(ts))
        .unwrap_or_else(|| "暂无记录".into());
    let (lib_cnt, item_cnt) = view
        .server_media_counts
        .get(&sid)
        .copied()
        .unwrap_or((0, 0));
    let can_scan = srv.kind != ProviderKind::FnOs;
    let sid_scan = sid.clone();

    v_flex()
        .w_full()
        .gap_2p5()
        .child(stats_kv_row("服务器名称", srv.name.clone()))
        .child(stats_kv_row("服务类型", srv.kind.display_name().to_string()))
        .child(stats_kv_row("登录账号", if srv.username.is_empty() { "API Key".into() } else { srv.username.clone() }))
        .child(stats_kv_row("当前状态", if srv.enabled { "已启用".into() } else { "已停用".into() }))
        .child(stats_kv_row("主用地址", active_url))
        .child(stats_kv_row("线路延迟", latency_text))
        .child(stats_kv_row("媒体库数量", if lib_cnt > 0 { format!("{lib_cnt} 个") } else { "尚未统计".into() }))
        .child(stats_kv_row("最近条目数", if item_cnt > 0 { format!("{item_cnt} 项") } else { "进入首页后自动统计".into() }))
        .child(stats_kv_row("上次观看", last_watched_text))
        .child(stats_kv_row("本地历史记录", format!("{} 条", view.modal_history_items.len())))
        .child(
            h_flex()
                .pt_2()
                .gap_2p5()
                .justify_end()
                .when(can_scan, |d| {
                    d.child(
                        gtv_secondary_pill_btn("st-scan", IconName::RefreshCw, "扫描媒体库")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.scan_server_library_action(&sid_scan, cx);
                            })),
                    )
                })
                .child(
                    gtv_primary_pill_btn("st-ok", IconName::Check, "完成").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.active_server_modal = None;
                            cx.notify();
                        },
                    )),
                ),
        )
        .into_any_element()
}

fn render_history_body(
    view: &BeaverAppView,
    sid: String,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    let srv_meta = view.servers.iter().find(|s| s.id == sid);
    let srv_name = srv_meta.map(|s| s.name.clone()).unwrap_or_default();
    let srv_kind = srv_meta.map(|s| s.kind).unwrap_or(ProviderKind::Emby);

    if view.modal_history_items.is_empty() {
        return div()
            .w_full()
            .py_8()
            .text_center()
            .text_xs()
            .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
            .child("该服务器暂无本地观看历史记录")
            .into_any_element();
    }

    let mut list = v_flex().w_full().gap_2();
    for (idx, h) in view.modal_history_items.iter().enumerate() {
        let pct = if h.duration_sec > 1.0 {
            ((h.position_sec / h.duration_sec) * 100.0).clamp(0.0, 100.0) as u32
        } else {
            0
        };
        let detail_text = format!(
            "{} / {} ({pct}%) · {}",
            BeaverAppView::fmt_sec(h.position_sec),
            BeaverAppView::fmt_sec(h.duration_sec),
            format_relative_watch_date(&h.updated_at)
        );
        let item_id = h.item_id.clone();
        let series_id = h.series_id.clone();
        let title = h.title.clone();
        let server_id = h.server_id.clone();
        let s_name = srv_name.clone();

        list = list.child(
            h_flex()
                .id(ElementId::Name(format!("hm-row-{idx}").into()))
                .w_full()
                .px_3p5()
                .py_2p5()
                .rounded_xl()
                .bg(rgba(GTV_SURFACE_ALT_RGBA))
                .border_1()
                .border_color(rgba(0xFFFF_FF10))
                .justify_between()
                .items_center()
                .gap_3()
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0x282C_38FF)))
                .child(
                    v_flex()
                        .min_w_0()
                        .flex_1()
                        .gap_0p5()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(h.title.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                                .child(detail_text),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                        .child(IconName::ChevronRight),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let stub = beaver_core::MediaItem {
                        id: item_id.clone(),
                        server_id: server_id.clone(),
                        server_name: s_name.clone(),
                        provider_kind: srv_kind,
                        title: title.clone(),
                        original_title: None,
                        kind: if series_id.is_some() {
                            beaver_core::MediaKind::Episode
                        } else {
                            beaver_core::MediaKind::Movie
                        },
                        year: None,
                        community_rating: None,
                        overview: String::new(),
                        poster_url: None,
                        backdrop_url: None,
                        still_url: None,
                        logo_url: None,
                        official_rating: None,
                        genres: Vec::new(),
                        tmdb_id: None,
                        imdb_id: None,
                        position_sec: 0.0,
                        duration_sec: 0.0,
                        played: false,
                        favorite: false,
                        resolution_tag: None,
                        series_id: series_id.clone(),
                        series_name: None,
                        season_number: None,
                        episode_number: None,
                        date_created: None,
                        premiere_date: None,
                        last_played_at: None,
                        extra_sources: Vec::new(),
                    };
                    this.active_server_modal = None;
                    this.open_detail(stub, cx);
                })),
        );
    }

    list.into_any_element()
}

fn render_confirm_delete_body(
    view: &BeaverAppView,
    sid: String,
    cx: &mut Context<BeaverAppView>,
) -> AnyElement {
    let srv_name = view
        .servers
        .iter()
        .find(|s| s.id == sid)
        .map(|s| s.name.clone())
        .unwrap_or_else(|| "该服务器".to_string());

    v_flex()
        .w_full()
        .gap_4()
        .child(
            div()
                .text_sm()
                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                .child(format!("确定要删除「{srv_name}」吗？")),
        )
        .child(
            div()
                .text_xs()
                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                .child("删除后将移除该服务器的连接配置与线路信息，此操作不可撤销。"),
        )
        .child(
            h_flex()
                .gap_2p5()
                .justify_end()
                .child(
                    gtv_secondary_pill_btn("del-cancel", IconName::X, "取消").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.active_server_modal = None;
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    Button::new("del-confirm")
                        .danger()
                        .label("确认删除")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.confirm_delete_server(sid.clone(), cx);
                        })),
                ),
        )
        .into_any_element()
}

// ─────────────────────────────────────────────────────────────────────────────
// 菜单行原语
// ─────────────────────────────────────────────────────────────────────────────

fn menu_divider() -> Div {
    div().w_full().h(px(1.)).my_1().bg(rgba(0xFFFF_FF14))
}

fn menu_simple_row(
    id: impl Into<ElementId>,
    icon: IconName,
    label: &'static str,
    danger: bool,
) -> Stateful<Div> {
    let color = if danger {
        rgba(0xF871_71FF)
    } else {
        rgba(GTV_TEXT_PRIMARY_RGBA)
    };
    div()
        .id(id)
        .w_full()
        .h(px(36.))
        .px_3()
        .rounded(px(10.))
        .flex()
        .items_center()
        .gap_3()
        .cursor_pointer()
        .text_sm()
        .text_color(color)
        .hover(|s| {
            if danger {
                s.bg(rgba(0xEF44_4424))
            } else {
                s.bg(rgba(0xFFFF_FF14))
            }
        })
        .child(div().flex_shrink_0().child(icon))
        .child(label)
}

fn menu_check_row(
    id: impl Into<ElementId>,
    icon: IconName,
    label: &'static str,
    checked: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .w_full()
        .h(px(36.))
        .px_3()
        .rounded(px(10.))
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .cursor_pointer()
        .text_sm()
        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
        .hover(|s| s.bg(rgba(0xFFFF_FF14)))
        .child(
            h_flex()
                .items_center()
                .gap_3()
                .child(div().flex_shrink_0().child(icon))
                .child(label),
        )
        .when(checked, |d| {
            d.child(
                div()
                    .flex_shrink_0()
                    .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                    .child(IconName::Check),
            )
        })
}

fn menu_row(
    id: impl Into<ElementId>,
    icon: IconName,
    label: &'static str,
    hint: Option<String>,
    tail_icon: IconName,
    _active: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .w_full()
        .h(px(36.))
        .px_3()
        .rounded(px(10.))
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .cursor_pointer()
        .text_sm()
        .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
        .hover(|s| s.bg(rgba(0xFFFF_FF14)))
        .child(
            h_flex()
                .items_center()
                .gap_3()
                .child(div().flex_shrink_0().child(icon))
                .child(label),
        )
        .child(
            h_flex()
                .items_center()
                .gap_1p5()
                .flex_shrink_0()
                .text_xs()
                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                .when_some(hint, |d, h| d.child(h))
                .child(tail_icon),
        )
}

fn menu_sub_item(id: ElementId, label: &'static str, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .w_full()
        .h(px(32.))
        .pl(px(34.))
        .pr_3()
        .rounded(px(8.))
        .flex()
        .items_center()
        .justify_between()
        .cursor_pointer()
        .text_xs()
        .text_color(if active {
            rgba(GTV_TEXT_PRIMARY_RGBA)
        } else {
            rgba(GTV_TEXT_SECONDARY_RGBA)
        })
        .hover(|s| s.bg(rgba(0xFFFF_FF10)).text_color(rgba(GTV_TEXT_PRIMARY_RGBA)))
        .child(label)
        .when(active, |d| d.child(IconName::Check))
}

fn stats_kv_row(label: &'static str, value: String) -> Div {
    h_flex()
        .w_full()
        .px_3()
        .py_2()
        .rounded_xl()
        .bg(rgba(GTV_SURFACE_ALT_RGBA))
        .justify_between()
        .items_center()
        .gap_4()
        .text_xs()
        .child(
            div()
                .flex_shrink_0()
                .text_color(rgba(GTV_TEXT_SECONDARY_RGBA))
                .child(label),
        )
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(rgba(GTV_TEXT_PRIMARY_RGBA))
                .child(value),
        )
}
