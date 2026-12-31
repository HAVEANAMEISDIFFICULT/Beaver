//! 真实 Emby 服务器全链路集成测试（默认 `#[ignore]`，仅通过环境变量传入凭据，零硬编码）
//!
//! 运行方式：
//!   $env:BEAVER_LIVE_URL="https://example.com"
//!   $env:BEAVER_LIVE_USER="username"
//!   $env:BEAVER_LIVE_PASS="password"
//!   cargo test -p beaver-provider --test live_emby_e2e -- --ignored --nocapture

use std::sync::Arc;
use std::time::{Duration, Instant};

use beaver_core::{
    ItemQuery, MediaKind, ProviderKind, ProxyMode, ServerConfig, ServerCredentials, ServerRoute,
};
use beaver_mpv::{MpvConfig, MpvEventNotification, MpvPlayer};
use beaver_net::HttpClientPool;
use beaver_provider::{EmbyProvider, MediaAggregator, MediaProvider};
use beaver_storage::{Database, ServerStore, default_db_path};
use beaver_ui_kit::{CANVAS_BG_RGB, build_hero_progressive_blur};

fn is_loopback_url(raw: &str) -> bool {
    let Ok(u) = url::Url::parse(raw) else {
        return true;
    };
    let Some(h) = u.host_str() else {
        return true;
    };
    let low = h.trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
    low == "localhost" || low == "127.0.0.1" || low == "::1" || low == "0.0.0.0"
}

fn redact_url(raw: &str) -> String {
    let Ok(mut u) = url::Url::parse(raw) else {
        return "<invalid-url>".into();
    };
    let mut kept = Vec::new();
    for (k, v) in u.query_pairs() {
        if k.eq_ignore_ascii_case("api_key") || k.eq_ignore_ascii_case("token") {
            kept.push((k.into_owned(), "***".into()));
        } else {
            kept.push((k.into_owned(), v.into_owned()));
        }
    }
    if !kept.is_empty() {
        let mut ser = u.query_pairs_mut();
        ser.clear();
        for (k, v) in kept {
            ser.append_pair(&k, &v);
        }
    }
    u.to_string()
}

fn probe_mpv_stream(url: &str, headers: &[(String, String)], label: &str) -> (bool, f64, usize) {
    let (mpv, rx) = MpvPlayer::new(MpvConfig::default()).expect("初始化无头 libmpv 失败");
    let proxy = beaver_win32::detect_windows_system_proxy();
    if let Err(e) = mpv.set_http_proxy(proxy.as_deref()) {
        println!("[MPV {label}] set_http_proxy warn: {e}");
    }
    mpv.load_file(url, 0.0, headers)
        .expect("libmpv load_file 失败");

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut loaded = false;
    let mut duration = 0.0;
    let mut tracks = 0usize;
    let mut end_err = None;

    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(MpvEventNotification::FileLoaded) => {
                loaded = true;
                duration = mpv.get_property_double("duration").unwrap_or(0.0);
                tracks = mpv.get_tracks().map(|t| t.len()).unwrap_or(0);
                if duration > 0.0 && tracks > 0 {
                    break;
                }
            }
            Ok(MpvEventNotification::Duration(d)) if d > 0.0 => {
                duration = d;
                if loaded {
                    tracks = mpv.get_tracks().map(|t| t.len()).unwrap_or(0);
                    if tracks > 0 {
                        break;
                    }
                }
            }
            Ok(MpvEventNotification::EndFile { reason, error }) => {
                end_err = Some((reason, error));
                break;
            }
            _ => {}
        }
    }
    mpv.shutdown();
    println!(
        "[MPV {label}] loaded={loaded} duration={duration:.1}s tracks={tracks} end_err={end_err:?}"
    );
    (loaded, duration, tracks)
}

#[tokio::test]
#[ignore]
async fn live_emby_full_e2e() {
    let (Ok(base_url), Ok(username), Ok(password)) = (
        std::env::var("BEAVER_LIVE_URL"),
        std::env::var("BEAVER_LIVE_USER"),
        std::env::var("BEAVER_LIVE_PASS"),
    ) else {
        println!("跳过活服测试：未设置 BEAVER_LIVE_URL / BEAVER_LIVE_USER / BEAVER_LIVE_PASS");
        return;
    };

    let base_url = ServerConfig::normalize_base_url(&base_url);
    let pool = HttpClientPool::new();
    let server_id = "live-emby-hills-test".to_string();
    let mut server = ServerConfig {
        id: server_id.clone(),
        name: "LiveEmby".into(),
        kind: ProviderKind::Emby,
        user_id: String::new(),
        username: username.clone(),
        access_token: String::new(),
        proxy_mode: ProxyMode::System,
        custom_proxy_url: None,
        sort_order: 0,
        enabled: true,
        routes: vec![ServerRoute {
            id: "r1".into(),
            server_id: server_id.clone(),
            label: "主线路".into(),
            base_url: base_url.clone(),
            priority: 0,
            last_latency_ms: None,
            is_active: true,
        }],
    };

    // 1. 认证（Hills Windows/1.7.3 + Emby Client="Hills Windows"）
    let t0 = Instant::now();
    let auth_provider = EmbyProvider::new(server.clone(), base_url.clone(), Some("r1".into()), pool.clone());
    let session = auth_provider
        .authenticate(&ServerCredentials::Password {
            username,
            password,
        })
        .await
        .expect("Emby 登录认证失败");
    println!(
        "[1.AUTH] OK in {}ms user={} uid={} token_len={}",
        t0.elapsed().as_millis(),
        session.username,
        session.user_id,
        session.access_token.len()
    );
    server.user_id = session.user_id;
    server.username = session.username;
    server.access_token = session.access_token;

    // 如显式请求，保存加密 token 到本地 beaver.db（不含明文密码）供真实 GUI 验证
    if std::env::var("BEAVER_SAVE_TO_DB").as_deref() == Ok("1") {
        let db = Database::open(&default_db_path()).expect("打开 beaver.db 失败");
        let store = ServerStore::new(db);
        store.upsert_server(&server).expect("写入服务器配置失败");
        println!("[DB] 已加密写入服务器配置至 {}", default_db_path().display());
    }

    let provider: Arc<dyn MediaProvider> = Arc::new(EmbyProvider::new(
        server.clone(),
        base_url.clone(),
        Some("r1".into()),
        pool.clone(),
    ));

    // 2. 首页并发聚合（媒体库 + 继续观看 + 12 库最新 + 轮播 Banner）
    let t1 = Instant::now();
    let home = MediaAggregator::fetch_home(vec![Arc::clone(&provider)], Some(&server_id)).await;
    println!(
        "[2.HOME] {}ms libs={} latest_rows={} resume={} banners={} warnings={:?}",
        t1.elapsed().as_millis(),
        home.libraries.len(),
        home.latest_by_library.len(),
        home.resume_items.len(),
        home.banners.len(),
        home.warnings
    );
    assert!(!home.libraries.is_empty(), "媒体库列表不应为空");
    assert!(home.warnings.is_empty(), "首页不应有超时或报错警告: {:?}", home.warnings);
    let resume_with_bg = home.resume_items.iter().filter(|i| i.backdrop_url.is_some()).count();
    let banner_with_bg = home.banners.iter().filter(|i| i.backdrop_url.is_some()).count();
    println!("[2.HOME_IMG] resume_with_bg={resume_with_bg}/{} banner_with_bg={banner_with_bg}/{}", home.resume_items.len(), home.banners.len());

    // 3. 封面 / 背景渐进模糊 / Logo 下载验证
    let client = pool.client_for_server(&server).expect("创建 HTTP 客户端失败");
    let sample_banner = home.banners.iter().find(|b| b.backdrop_url.is_some()).expect("未找到带 Backdrop 的 Banner");
    let poster_bytes = client
        .get(sample_banner.poster_url.as_deref().unwrap())
        .send()
        .await
        .expect("海报下载失败")
        .bytes()
        .await
        .expect("读取海报字节失败");
    let backdrop_bytes = client
        .get(sample_banner.backdrop_url.as_deref().unwrap())
        .send()
        .await
        .expect("剧照下载失败")
        .bytes()
        .await
        .expect("读取剧照字节失败");
    let blur_png =
        build_hero_progressive_blur(&backdrop_bytes, CANVAS_BG_RGB).expect("生成 Hero 渐进模糊图失败");
    let logo_ok = if let Some(lu) = &sample_banner.logo_url {
        client.get(lu).send().await.map(|r| r.status().is_success()).unwrap_or(false)
    } else {
        false
    };
    println!(
        "[3.IMAGES] item='{}' poster={}B backdrop={}B hero_blur_png={}B logo_ok={logo_ok}",
        sample_banner.title,
        poster_bytes.len(),
        backdrop_bytes.len(),
        blur_png.len()
    );
    assert!(poster_bytes.len() > 1000);
    assert!(blur_png.len() > 1000);

    // 4. 分类浏览、收藏、搜索与单库分页
    let movies = provider
        .query_items(&ItemQuery {
            media_kind: Some(MediaKind::Movie),
            limit: 12,
            ..Default::default()
        })
        .await
        .expect("电影查询失败");
    let series = provider
        .query_items(&ItemQuery {
            media_kind: Some(MediaKind::Series),
            limit: 12,
            ..Default::default()
        })
        .await
        .expect("剧集查询失败");
    let favs = provider
        .query_items(&ItemQuery {
            only_favorite: true,
            limit: 12,
            ..Default::default()
        })
        .await
        .expect("收藏查询失败");
    let first_lib = &home.libraries[0];
    let lib_page1 = provider
        .query_items(&ItemQuery {
            library_id: Some(first_lib.id.clone()),
            start_index: 0,
            limit: 10,
            ..Default::default()
        })
        .await
        .expect("单库分页第 1 页失败");
    let lib_page2 = provider
        .query_items(&ItemQuery {
            library_id: Some(first_lib.id.clone()),
            start_index: 10,
            limit: 10,
            ..Default::default()
        })
        .await
        .expect("单库分页第 2 页失败");
    let search_hits = provider.search("的", 10).await.expect("搜索失败");
    println!(
        "[4.BROWSE] movies={} series={} favs={} lib('{}') p1={} p2={} search('的')={}",
        movies.total_count,
        series.total_count,
        favs.total_count,
        first_lib.name,
        lib_page1.items.len(),
        lib_page2.items.len(),
        search_hits.len()
    );
    assert!(movies.total_count > 0 && series.total_count > 0);
    assert!(!lib_page1.items.is_empty());

    // 5. 详情、选集与单集切换解析
    let target_series = series
        .items
        .iter()
        .find(|s| s.kind == MediaKind::Series)
        .expect("未找到剧集");
    let detail = provider
        .get_item_detail(&target_series.id)
        .await
        .expect("剧集详情失败");
    let tree = provider
        .get_seasons_and_episodes(&target_series.id)
        .await
        .expect("获取季/集选集树失败");
    let all_eps: Vec<_> = tree
        .episodes_by_season
        .iter()
        .flat_map(|(_, eps)| eps.iter())
        .collect();
    println!(
        "[5.SERIES] title='{}' genres={:?} people={} seasons={} total_eps={}",
        detail.item.title,
        detail.genres,
        detail.people.len(),
        tree.seasons.len(),
        all_eps.len()
    );
    assert!(!all_eps.is_empty(), "剧集不应无分集");

    // 6. 播放直链解析 + 真实 libmpv 解码读轨（电影 + 剧集第 1 集 + 选集第 2 集）
    let sample_movie = movies.items.first().expect("未找到电影");
    let movie_pb = provider
        .resolve_playback(&sample_movie.id, None)
        .await
        .expect("电影播放直链解析失败");
    assert!(!is_loopback_url(&movie_pb.media_url), "电影播放地址不应为回环地址: {}", movie_pb.media_url);
    println!(
        "[6.MOVIE_PB] title='{}' url={} strm_redirect={} ext_subs={}",
        sample_movie.title,
        redact_url(&movie_pb.media_url),
        movie_pb.is_strm_redirect,
        movie_pb.external_subtitles.len()
    );
    let (m_loaded, m_dur, m_tracks) =
        probe_mpv_stream(&movie_pb.media_url, &movie_pb.http_headers, "MOVIE");
    assert!(m_loaded && m_dur > 0.0 && m_tracks > 0, "电影 libmpv 真实加载失败");

    let ep1 = all_eps[0];
    let ep1_pb = provider
        .resolve_playback(&ep1.id, None)
        .await
        .expect("第 1 集播放直链解析失败");
    assert!(!is_loopback_url(&ep1_pb.media_url), "第 1 集播放地址不应为回环地址: {}", ep1_pb.media_url);
    println!(
        "[6.EP1_PB] ep='{}' url={} ext_subs={}",
        ep1.title,
        redact_url(&ep1_pb.media_url),
        ep1_pb.external_subtitles.len()
    );
    let (e1_loaded, e1_dur, e1_tracks) =
        probe_mpv_stream(&ep1_pb.media_url, &ep1_pb.http_headers, "EP1");
    assert!(e1_loaded && e1_dur > 0.0 && e1_tracks > 0, "剧集第 1 集 libmpv 真实加载失败");

    if all_eps.len() > 1 {
        let ep2 = all_eps[1];
        let ep2_pb = provider
            .resolve_playback(&ep2.id, None)
            .await
            .expect("第 2 集播放直链解析失败");
        assert!(!is_loopback_url(&ep2_pb.media_url), "第 2 集播放地址不应为回环地址");
        println!(
            "[6.EP2_PB] ep='{}' url={}",
            ep2.title,
            redact_url(&ep2_pb.media_url)
        );
    }

    // 7. 远程字幕搜索只读检查（若服务器禁用或无结果不阻断）
    match provider.search_remote_subtitles(&sample_movie.id, "chi").await {
        Ok(subs) => println!("[7.SUBS] remote_subtitles={}", subs.len()),
        Err(e) => println!("[7.SUBS] remote_subtitles_warn={e}"),
    }

    println!("=== LIVE EMBY E2E ALL PASSED ===");
}
