#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

extern crate gpui_kit as gpui;

mod app_ui;
mod external_player;
mod motion;
mod state;
mod supervisor;
mod views;

use app_ui::BeaverAppView;
use beaver_win32::{BeaverDeepLink, apply_window_icon, extract_hwnd_from_raw, parse_beaver_url};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;
use raw_window_handle::HasWindowHandle;
use state::AppServices;
use tracing::info;
use tracing_subscriber::EnvFilter;

fn main() {
    beaver_core::install_panic_hook("beaver-app");
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    // 为异步网络、多服聚合、图片下载、渐进模糊处理与播放进度上报启动独立 tokio 运行时
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("创建 tokio 运行时失败");

    let services = AppServices::initialize(rt.handle().clone()).expect("初始化 Beaver 服务失败");
    info!("Beaver 主程序 (沉浸式 UI) 启动中...");

    let initial_deep_link: Option<BeaverDeepLink> = std::env::args()
        .skip(1)
        .find_map(|arg| parse_beaver_url(&arg));
    if let Some(ref dl) = initial_deep_link {
        info!("检测到 beaver:// 启动深链: {:?}", dl);
    }

    let app = gpui_kit::application().with_assets(gpui_kit::assets::AllAssets);
    app.run(move |cx| {
        gpui_kit::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);

        // 完全无边框通顶窗口：Hero 封面从 y=0 开始，顶部由悬浮毛玻璃胶囊栏接管拖拽与窗口控制
        let window_options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(820.)), cx)),
            titlebar: Some(TitlebarOptions {
                title: Some("Beaver".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            window_background: WindowBackgroundAppearance::MicaBackdrop,
            ..Default::default()
        };

        let svc = services.clone();
        let deep_link = initial_deep_link.clone();
        gpui_kit::open_window(window_options, cx, move |window, cx| {
            let main_hwnd = window
                .window_handle()
                .ok()
                .and_then(|raw| extract_hwnd_from_raw(raw.as_raw()))
                .unwrap_or(0);
            if main_hwnd != 0 {
                apply_window_icon(main_hwnd);
            }
            cx.new(|cx| BeaverAppView::new(svc, main_hwnd, deep_link, window, cx))
        })
        .detach_and_log_err(cx);
    });
}
