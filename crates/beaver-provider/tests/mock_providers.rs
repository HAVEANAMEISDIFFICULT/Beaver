use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use beaver_core::{
    PlaybackQuality, PlaybackResolveOptions, ProviderKind, ProxyMode, RequestIdentity,
    ServerConfig, ServerCredentials, ServerRoute, SkipSegmentKind,
};
use beaver_net::HttpClientPool;
use beaver_provider::{
    EmbyProvider, FnosProvider, JellyfinProvider, MediaAggregator, MediaProvider, RoutedProvider,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn spawn_router<F>(handler: F) -> String
where
    F: Fn(&str) -> (u16, String) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handler = Arc::new(handler);
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let h = Arc::clone(&handler);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let (status, body) = h(&req);
                let reason = match status {
                    200 => "OK",
                    404 => "Not Found",
                    502 => "Bad Gateway",
                    _ => "OK",
                };
                let resp = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    format!("http://{addr}")
}

fn mock_server(id: &str, name: &str, kind: ProviderKind, base_url: String) -> ServerConfig {
    ServerConfig {
        id: id.into(),
        name: name.into(),
        kind,
        user_id: "u1".into(),
        username: "tester".into(),
        access_token: "tok-abc".into(),
        proxy_mode: ProxyMode::Direct,
        custom_proxy_url: None,
        sort_order: 0,
        enabled: true,
        routes: vec![ServerRoute {
            id: format!("{id}-r1"),
            server_id: id.into(),
            label: "主线路".into(),
            base_url,
            priority: 0,
            last_latency_ms: None,
            is_active: true,
        }],
    }
}

#[tokio::test]
async fn emby_mock_auth_libraries_playback_and_intro_chapters() {
    let base = spawn_router(|req| {
        if req.starts_with("POST /Users/AuthenticateByName") {
            return (
                200,
                r#"{"AccessToken":"emby-tok","User":{"Id":"u1","Name":"Alice"}}"#.into(),
            );
        }
        if req.starts_with("GET /Users/u1/Views") {
            return (
                200,
                r#"{"Items":[{"Id":"lib-1","Name":"电影","Type":"CollectionFolder","CollectionType":"movies","ImageTags":{"Primary":"tag1"}}],"TotalRecordCount":1}"#.into(),
            );
        }
        if req.starts_with("POST /Items/m1/PlaybackInfo") {
            return (
                200,
                r#"{"MediaSources":[{"Id":"ms1","Name":"4K","Container":"mkv","MediaStreams":[{"Index":0,"Type":"Video","Width":3840,"VideoRangeType":"DOVI"},{"Index":2,"Type":"Subtitle","Codec":"ass","Language":"chi","DisplayTitle":"简中特效","IsExternal":true}]}]}"#.into(),
            );
        }
        if req.starts_with("GET /Users/u1/Items/m1?") {
            return (
                200,
                r#"{"Id":"m1","Name":"沙丘2","Type":"Movie","RunTimeTicks":60000000000,"Chapters":[{"Name":"Intro","StartPositionTicks":0},{"Name":"Main","StartPositionTicks":900000000}]}"#.into(),
            );
        }
        (404, "{}".into())
    })
    .await;

    let pool = HttpClientPool::new();
    let srv = mock_server("emby-1", "家里 Emby", ProviderKind::Emby, base.clone());
    let p = EmbyProvider::new(srv, base, Some("r1".into()), pool);

    let session = p
        .authenticate(&ServerCredentials::Password {
            username: "Alice".into(),
            password: "pw".into(),
        })
        .await
        .unwrap();
    assert_eq!(session.access_token, "emby-tok");

    let libs = p.get_libraries().await.unwrap();
    assert_eq!(libs.len(), 1);
    assert!(libs[0].poster_url.as_ref().unwrap().contains("maxWidth=560"));

    let playback = p.resolve_playback("m1", None).await.unwrap();
    assert!(playback.media_url.contains("/Videos/m1/stream.mkv"));
    assert_eq!(playback.external_subtitles.len(), 1);
    assert_eq!(playback.external_subtitles[0].codec, "ass");

    let segs = p.get_intro_segments("m1").await.unwrap();
    assert_eq!(segs.len(), 1);
    assert_eq!(segs[0].kind, SkipSegmentKind::Intro);
    assert!((segs[0].end_sec - 90.0).abs() < 0.01);
}

#[tokio::test]
async fn jellyfin_mock_uses_authorization_header_and_media_segments() {
    let saw_auth = Arc::new(AtomicUsize::new(0));
    let saw_auth_c = Arc::clone(&saw_auth);
    let base = spawn_router(move |req| {
        if req.to_ascii_lowercase().contains("authorization: mediabrowser") {
            saw_auth_c.fetch_add(1, Ordering::SeqCst);
        }
        if req.starts_with("GET /MediaSegments/ep1") {
            return (
                200,
                r#"{"Items":[{"Type":"Intro","StartTicks":100000000,"EndTicks":1000000000}]}"#.into(),
            );
        }
        (404, "{}".into())
    })
    .await;

    let pool = HttpClientPool::new();
    let srv = mock_server("jf-1", "Jellyfin", ProviderKind::Jellyfin, base.clone());
    let p = JellyfinProvider::new(srv, base, Some("r1".into()), pool);

    let segs = p.get_intro_segments("ep1").await.unwrap();
    assert_eq!(segs.len(), 1);
    assert!((segs[0].start_sec - 10.0).abs() < 0.01);
    assert!((segs[0].end_sec - 100.0).abs() < 0.01);
    assert!(saw_auth.load(Ordering::SeqCst) >= 1);
}

#[tokio::test]
async fn emby_remote_subtitle_search_and_jellyfin_trickplay() {
    let base = spawn_router(|req| {
        if req.starts_with("GET /Items/m1/RemoteSearch/Subtitles/chi") {
            return (
                200,
                r#"[{"Id":"sub-1","Name":"简中特效字幕","Format":"ass","ProviderName":"OpenSubtitles","ThreeLetterISOLanguageName":"chi","DownloadCount":1200}]"#.into(),
            );
        }
        if req.starts_with("GET /Users/u1/Items/ep1?Fields=Trickplay") {
            return (
                200,
                r#"{"Id":"ep1","Trickplay":{"ms1":{"320":{"Width":320,"Height":180,"TileWidth":10,"TileHeight":10,"Interval":10000,"ThumbnailCount":144}}}}"#.into(),
            );
        }
        (404, "{}".into())
    })
    .await;

    let pool = HttpClientPool::new();
    let emby_srv = mock_server("emby-s", "Emby Sub", ProviderKind::Emby, base.clone());
    let emby = EmbyProvider::new(emby_srv, base.clone(), Some("r1".into()), pool.clone());
    let subs = emby.search_remote_subtitles("m1", "chi").await.unwrap();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].id, "sub-1");
    assert_eq!(subs[0].format, "ass");
    assert_eq!(subs[0].downloads, Some(1200));

    let jf_srv = mock_server("jf-t", "JF Trickplay", ProviderKind::Jellyfin, base.clone());
    let jf = JellyfinProvider::new(jf_srv, base, Some("r1".into()), pool);
    let tp = jf.get_trickplay_info("ep1").await.unwrap().expect("trickplay expected");
    assert_eq!(tp.width, 320);
    assert_eq!(tp.height, 180);
    assert_eq!(tp.tile_width, 10);
    assert_eq!(tp.interval_ms, 10_000);
    assert!(tp.tile_url_template.contains("/Videos/ep1/Trickplay/320/{index}.jpg"));
}

#[tokio::test]
async fn emby_admin_ops_and_fnos_unsupported() {
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = Arc::clone(&calls);
    let base = spawn_router(move |req| {
        if req.starts_with("POST /Library/Refresh")
            || req.starts_with("POST /Items/m1/Refresh")
            || req.starts_with("POST /Items/m1 ")
            || req.starts_with("DELETE /Videos/m1/Subtitles/2")
        {
            calls_c.fetch_add(1, Ordering::SeqCst);
            return (200, "{}".into());
        }
        if req.starts_with("GET /Users/u1/Items/m1 ") {
            return (200, r#"{"Id":"m1","Name":"旧标题","Overview":"旧简介"}"#.into());
        }
        (404, "{}".into())
    })
    .await;

    let pool = HttpClientPool::new();
    let emby_srv = mock_server("emby-admin", "Emby Admin", ProviderKind::Emby, base.clone());
    let emby = EmbyProvider::new(emby_srv, base.clone(), Some("r1".into()), pool.clone());

    emby.refresh_library(None).await.unwrap();
    emby.refresh_item_metadata("m1", true).await.unwrap();
    emby.update_item_overview("m1", Some("新标题"), Some("新简介"))
        .await
        .unwrap();
    emby.delete_subtitle("m1", 2).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 4);

    let fn_srv = mock_server("fn-u", "FnOS", ProviderKind::FnOs, base.clone());
    let fnos = FnosProvider::new(fn_srv, base, Some("r1".into()), pool);
    assert!(matches!(
        fnos.refresh_library(None).await,
        Err(beaver_provider::ProviderError::Unsupported(_))
    ));
}

#[tokio::test]
async fn fnos_mock_sends_authx_and_attaches_subtitle_headers() {
    let saw_authx = Arc::new(AtomicUsize::new(0));
    let saw_authx_c = Arc::clone(&saw_authx);
    let base = spawn_router(move |req| {
        if req.to_ascii_lowercase().contains("authx: nonce=")
            && req.to_ascii_lowercase().contains("x-trim-client: beaver")
        {
            saw_authx_c.fetch_add(1, Ordering::SeqCst);
        }
        if req.starts_with("GET /v/api/v1/mdb/list") {
            return (
                200,
                r#"{"code":0,"data":[{"guid":"mdb-1","name":"飞牛电影库","category":"movie"}]}"#.into(),
            );
        }
        if req.starts_with("POST /v/api/v1/play/info") {
            return (
                200,
                r#"{"code":0,"data":{"url":"/v/stream/abc.mkv","ts":42.5,"subtitles":[{"title":"中英双语","lang":"zh","format":"ass","url":"/v/sub/1.ass","headers":{"X-Sub-Token":"sub-secret"}}]}}"#.into(),
            );
        }
        (404, r#"{"code":404}"#.into())
    })
    .await;

    let pool = HttpClientPool::new();
    let srv = mock_server("fn-1", "飞牛 NAS", ProviderKind::FnOs, base.clone());
    let p = FnosProvider::new(srv, base, Some("r1".into()), pool);

    let libs = p.get_libraries().await.unwrap();
    assert_eq!(libs.len(), 1);
    assert_eq!(libs[0].name, "飞牛电影库");

    let play = p.resolve_playback("item-1", None).await.unwrap();
    assert!((play.start_position_sec - 42.5).abs() < 0.01);
    assert_eq!(play.external_subtitles.len(), 1);
    assert!(
        play.external_subtitles[0]
            .http_headers
            .iter()
            .any(|(k, v)| k == "X-Sub-Token" && v == "sub-secret")
    );
    assert!(saw_authx.load(Ordering::SeqCst) >= 2);
}

#[tokio::test]
async fn routed_provider_fails_over_from_502_to_healthy_backup() {
    let bad = spawn_router(|_| (502, "".into())).await;
    let good = spawn_router(|req| {
        if req.starts_with("GET /Users/u1/Views") {
            return (
                200,
                r#"{"Items":[{"Id":"lib-ok","Name":"备线库","Type":"CollectionFolder"}],"TotalRecordCount":1}"#.into(),
            );
        }
        (404, "{}".into())
    })
    .await;

    let mut srv = mock_server("s1", "双线 Emby", ProviderKind::Emby, bad);
    srv.routes.push(ServerRoute {
        id: "s1-r2".into(),
        server_id: "s1".into(),
        label: "备用线路".into(),
        base_url: good,
        priority: 1,
        last_latency_ms: None,
        is_active: false,
    });

    let switched = Arc::new(AtomicUsize::new(0));
    let switched_c = Arc::clone(&switched);
    let cb = Arc::new(move |_sid: &str, rid: &str| {
        assert_eq!(rid, "s1-r2");
        switched_c.fetch_add(1, Ordering::SeqCst);
    });

    let routed = RoutedProvider::new(srv, HttpClientPool::new(), Some(cb));
    let libs = routed.get_libraries().await.unwrap();
    assert_eq!(libs[0].name, "备线库");
    assert_eq!(switched.load(Ordering::SeqCst), 1);
    assert_eq!(routed.current_route_id().as_deref(), Some("s1-r2"));
}

#[tokio::test]
async fn aggregator_dedups_by_tmdb_and_isolates_failing_server() {
    let s1_url = spawn_router(|req| {
        if req.starts_with("GET /Users/u1/Items?") {
            return (
                200,
                r#"{"Items":[{"Id":"a1","Name":"沙丘2","Type":"Movie","ProviderIds":{"Tmdb":"693134"}}],"TotalRecordCount":1}"#.into(),
            );
        }
        (404, "{}".into())
    })
    .await;

    let s2_url = spawn_router(|req| {
        if req.starts_with("GET /Users/u1/Items?") {
            return (
                200,
                r#"{"Items":[{"Id":"b1","Name":"Dune: Part Two","Type":"Movie","ProviderIds":{"Tmdb":"693134"}}],"TotalRecordCount":1}"#.into(),
            );
        }
        (404, "{}".into())
    })
    .await;

    let bad_url = spawn_router(|_| (502, "".into())).await;

    let pool = HttpClientPool::new();
    let p1: Arc<dyn MediaProvider> = Arc::new(EmbyProvider::new(
        mock_server("s1", "服A", ProviderKind::Emby, s1_url.clone()),
        s1_url,
        None,
        pool.clone(),
    ));
    let p2: Arc<dyn MediaProvider> = Arc::new(JellyfinProvider::new(
        mock_server("s2", "服B", ProviderKind::Jellyfin, s2_url.clone()),
        s2_url,
        None,
        pool.clone(),
    ));
    let p3: Arc<dyn MediaProvider> = Arc::new(EmbyProvider::new(
        mock_server("s3", "故障服", ProviderKind::Emby, bad_url.clone()),
        bad_url,
        None,
        pool,
    ));

    let res = MediaAggregator::global_search(vec![p1, p2, p3], "沙丘", 10).await;
    assert_eq!(res.merged.len(), 1, "同 TMDB ID 应合并为 1 条");
    assert_eq!(res.merged[0].extra_sources.len(), 1, "应保留跨服额外来源");
    assert_eq!(res.warnings.len(), 1, "故障服应产生降级警告而不影响结果");
}

#[tokio::test]
async fn emby_and_jellyfin_switch_request_identity_dynamically() {
    let captured = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_c = Arc::clone(&captured);
    let base = spawn_router(move |req| {
        if let Ok(mut list) = captured_c.lock() {
            list.push(req.to_string());
        }
        if req.starts_with("POST /Items/m1/PlaybackInfo") {
            return (
                200,
                r#"{"MediaSources":[{"Id":"ms1","Name":"1080p","Container":"mkv","MediaStreams":[]}]}"#.into(),
            );
        }
        if req.starts_with("GET /MediaSegments/ep1") {
            return (200, r#"{"Items":[]}"#.into());
        }
        (404, "{}".into())
    })
    .await;

    let pool = HttpClientPool::new();
    assert_eq!(pool.request_identity(), RequestIdentity::Hills);

    let emby_srv = mock_server("emby-id", "Emby", ProviderKind::Emby, base.clone());
    let emby = EmbyProvider::new(emby_srv, base.clone(), Some("r1".into()), pool.clone());
    let jf_srv = mock_server("jf-id", "Jellyfin", ProviderKind::Jellyfin, base.clone());
    let jf = JellyfinProvider::new(jf_srv, base, Some("r1".into()), pool.clone());

    // 默认 Hills 身份
    let pb_hills = emby.resolve_playback("m1", None).await.unwrap();
    assert!(
        pb_hills
            .http_headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("user-agent") && v == "Hills Windows/1.7.3")
    );
    {
        let reqs = captured.lock().unwrap();
        let req = reqs
            .iter()
            .rev()
            .find(|r| r.starts_with("POST /Items/m1/PlaybackInfo"))
            .expect("expected hills playback request");
        let lower = req.to_ascii_lowercase();
        assert!(lower.contains("user-agent: hills windows/1.7.3"), "got: {req}");
        assert!(
            lower.contains("x-emby-authorization: emby client=\"hills windows\""),
            "got: {req}"
        );
        assert!(lower.contains("deviceid=\"hills-win-emby-id\""), "got: {req}");
        assert!(lower.contains("version=\"1.7.3\""), "got: {req}");
        assert!(req.contains("\"Name\":\"Hills Windows\""), "got: {req}");

        let probe = reqs
            .iter()
            .rev()
            .find(|r| r.starts_with("GET /Videos/m1/stream.mkv"))
            .expect("expected hills stream probe");
        assert!(
            probe
                .to_ascii_lowercase()
                .contains("user-agent: hills windows/1.7.3"),
            "got: {probe}"
        );
    }

    // 动态切换至 Beaver（不重建 Provider）
    pool.set_request_identity(RequestIdentity::Beaver);
    assert_eq!(pool.request_identity(), RequestIdentity::Beaver);

    let beaver_ver = env!("CARGO_PKG_VERSION");
    let beaver_ua = format!("Beaver/{beaver_ver}");
    let beaver_ua_lower = format!("user-agent: beaver/{beaver_ver}");
    let beaver_ver_attr = format!("version=\"{beaver_ver}\"");

    let pb_beaver = emby.resolve_playback("m1", None).await.unwrap();
    assert!(
        pb_beaver
            .http_headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("user-agent") && v == &beaver_ua)
    );
    {
        let reqs = captured.lock().unwrap();
        let req = reqs
            .iter()
            .rev()
            .find(|r| r.starts_with("POST /Items/m1/PlaybackInfo"))
            .expect("expected beaver playback request");
        let lower = req.to_ascii_lowercase();
        assert!(lower.contains(&beaver_ua_lower), "got: {req}");
        assert!(
            lower.contains("x-emby-authorization: emby client=\"beaver\""),
            "got: {req}"
        );
        assert!(lower.contains("deviceid=\"beaver-win-emby-id\""), "got: {req}");
        assert!(lower.contains(&beaver_ver_attr), "got: {req}");
        assert!(req.contains("\"Name\":\"Beaver\""), "got: {req}");

        let probe = reqs
            .iter()
            .rev()
            .find(|r| r.starts_with("GET /Videos/m1/stream.mkv"))
            .expect("expected beaver stream probe");
        assert!(
            probe
                .to_ascii_lowercase()
                .contains(&beaver_ua_lower),
            "got: {probe}"
        );
    }

    // 验证 Jellyfin 同样实时切换
    let _ = jf.get_intro_segments("ep1").await.unwrap();
    {
        let reqs = captured.lock().unwrap();
        let req = reqs.last().expect("expected jellyfin request");
        let lower = req.to_ascii_lowercase();
        assert!(lower.contains(&beaver_ua_lower), "got: {req}");
        assert!(
            lower.contains("authorization: mediabrowser client=\"beaver\""),
            "got: {req}"
        );
    }
}

#[tokio::test]
async fn emby_strm_direct_play_toggle_and_hls_transcode_fallback() {
    let captured = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_c = Arc::clone(&captured);
    let base = spawn_router(move |req| {
        if let Ok(mut list) = captured_c.lock() {
            list.push(req.to_string());
        }
        if req.starts_with("POST /Items/strm1/PlaybackInfo") {
            return (
                200,
                r#"{"MediaSources":[{"Id":"ms-strm","Name":"4K STRM","Container":"mkv","Protocol":"Http","IsRemote":true,"Path":"https://cdn.example.net/movie.mkv","DirectStreamUrl":"/Videos/strm1/stream.mkv?Static=true&MediaSourceId=ms-strm","MediaStreams":[]}]}"#.into(),
            );
        }
        if req.starts_with("POST /Items/tx1/PlaybackInfo") {
            return (
                200,
                r#"{"MediaSources":[{"Id":"ms-tx","Name":"4K","Container":"mkv","TranscodingUrl":"/videos/tx1/main.m3u8?VideoCodec=h264","MediaStreams":[]}]}"#.into(),
            );
        }
        if req.starts_with("POST /Items/notx1/PlaybackInfo") {
            return (
                200,
                r#"{"MediaSources":[{"Id":"ms-notx","Name":"4K","Container":"mkv","DirectStreamUrl":"/Videos/notx1/stream.mkv?Static=true&MediaSourceId=ms-notx","MediaStreams":[]}]}"#.into(),
            );
        }
        (404, "{}".into())
    })
    .await;

    let pool = HttpClientPool::new();
    let srv = mock_server("emby-play", "Emby", ProviderKind::Emby, base.clone());
    let emby = EmbyProvider::new(srv, base, Some("r1".into()), pool);

    // 1. strm_direct_play = true 优先直连 STRM Path
    let direct_opts = PlaybackResolveOptions {
        strm_direct_play: true,
        strip_cross_origin_token: true,
        quality: PlaybackQuality::Original,
    };
    let info_direct = emby
        .resolve_playback_with_options("strm1", None, &direct_opts)
        .await
        .unwrap();
    assert_eq!(info_direct.media_url, "https://cdn.example.net/movie.mkv");
    assert!(info_direct.is_strm_redirect);
    assert!(!info_direct.is_transcoding);

    // 2. strm_direct_play = false 改走服务端代理 DirectStreamUrl
    let proxy_opts = PlaybackResolveOptions {
        strm_direct_play: false,
        strip_cross_origin_token: true,
        quality: PlaybackQuality::Original,
    };
    let info_proxy = emby
        .resolve_playback_with_options("strm1", None, &proxy_opts)
        .await
        .unwrap();
    assert!(info_proxy.media_url.contains("/Videos/strm1/stream.mkv"));
    assert!(!info_proxy.media_url.contains("cdn.example.net"));
    assert!(!info_proxy.is_transcoding);

    // 3. 服务端 HLS 转码画质请求，返回 TranscodingUrl 并自动补 api_key
    let tx_opts = PlaybackResolveOptions {
        strm_direct_play: true,
        strip_cross_origin_token: true,
        quality: PlaybackQuality::Transcode10M,
    };
    let info_tx = emby
        .resolve_playback_with_options("tx1", None, &tx_opts)
        .await
        .unwrap();
    assert!(info_tx.is_transcoding);
    assert_eq!(info_tx.active_quality, PlaybackQuality::Transcode10M);
    assert!(info_tx.media_url.contains("/videos/tx1/main.m3u8"));
    assert!(info_tx.media_url.contains("api_key=tok-abc"));
    {
        let reqs = captured.lock().unwrap();
        let req = reqs
            .iter()
            .rev()
            .find(|r| r.starts_with("POST /Items/tx1/PlaybackInfo"))
            .expect("expected transcode playback request");
        assert!(req.contains("\"EnableDirectPlay\":false"), "got: {req}");
        assert!(req.contains("\"MaxStreamingBitrate\":10000000"), "got: {req}");
        assert!(req.contains("\"Protocol\":\"hls\""), "got: {req}");
    }

    // 4. 服务端未开启转码时优雅回退原画直连
    let info_fb = emby
        .resolve_playback_with_options("notx1", None, &tx_opts)
        .await
        .unwrap();
    assert!(!info_fb.is_transcoding);
    assert_eq!(info_fb.active_quality, PlaybackQuality::Original);
    assert!(info_fb.media_url.contains("/Videos/notx1/stream.mkv"));
}

#[tokio::test]
async fn emby_episodes_map_distinct_per_episode_stills_without_inheriting_series_poster() {
    let base = spawn_router(|req| {
        if req.starts_with("GET /Shows/s1/Seasons?") {
            return (
                200,
                r#"{"Items":[{"Id":"season1","Name":"第 1 季","Type":"Season","IndexNumber":1,"ChildCount":4}],"TotalRecordCount":1}"#.into(),
            );
        }
        if req.starts_with("GET /Shows/s1/Episodes?") {
            return (
                200,
                r#"{"Items":[
                    {"Id":"ep1","Name":"第一集","Type":"Episode","SeriesId":"s1","ParentIndexNumber":1,"IndexNumber":1,"ImageTags":{"Primary":"p1"},"ParentBackdropItemId":"s1","ParentBackdropImageTags":["sb"]},
                    {"Id":"ep2","Name":"第二集","Type":"Episode","SeriesId":"s1","ParentIndexNumber":1,"IndexNumber":2,"ImageTags":{"Primary":"p2"},"ParentBackdropItemId":"s1","ParentBackdropImageTags":["sb"]},
                    {"Id":"ep3","Name":"第三集","Type":"Episode","SeriesId":"s1","ParentIndexNumber":1,"IndexNumber":3,"ImageTags":{"Thumb":"t3"},"ParentBackdropItemId":"s1","ParentBackdropImageTags":["sb"]},
                    {"Id":"ep4","Name":"第四集","Type":"Episode","SeriesId":"s1","ParentIndexNumber":1,"IndexNumber":4,"SeriesPrimaryImageTag":"sp","ParentBackdropItemId":"s1","ParentBackdropImageTags":["sb"]}
                ],"TotalRecordCount":4}"#.into(),
            );
        }
        (404, "{}".into())
    })
    .await;

    let pool = HttpClientPool::new();
    let srv = mock_server("emby-ep", "Emby Ep", ProviderKind::Emby, base.clone());
    let emby = EmbyProvider::new(srv, base, Some("r1".into()), pool);
    let tree = emby.get_seasons_and_episodes("s1").await.unwrap();
    let eps = &tree.episodes_by_season[0].1;
    assert_eq!(eps.len(), 4);

    // ep1/ep2 使用各自独立的 Primary 512px 截图（适配 D3D11 共享图集），同时 backdrop_url 仍指向共享整剧背景
    let s1 = eps[0].still_url.as_deref().expect("ep1 still_url expected");
    assert!(s1.contains("/Items/ep1/Images/Primary?maxWidth=512"), "got: {s1}");
    assert!(s1.contains("tag=p1"), "got: {s1}");
    assert!(
        eps[0].backdrop_url.as_deref().unwrap().contains("/Items/s1/Images/Backdrop"),
        "ep1 backdrop should inherit series backdrop"
    );

    let s2 = eps[1].still_url.as_deref().expect("ep2 still_url expected");
    assert!(s2.contains("/Items/ep2/Images/Primary?maxWidth=512"), "got: {s2}");
    assert_ne!(s1, s2);

    // ep3 无 Primary 时回退自身 Thumb 512px
    let s3 = eps[2].still_url.as_deref().expect("ep3 still_url expected");
    assert!(s3.contains("/Items/ep3/Images/Thumb?maxWidth=512"), "got: {s3}");
    assert!(s3.contains("tag=t3"), "got: {s3}");

    // ep4 无任何自身图时 still_url / episode_still_url 必须为 None，不误用竖版整剧海报
    assert!(eps[3].still_url.is_none());
    assert!(eps[3].episode_still_url().is_none());
    let p4 = eps[3].poster_url.as_deref().unwrap();
    assert!(
        p4.contains("/Items/s1/Images/Primary?maxWidth=320"),
        "poster_url keeps 320px fallback for vertical grids, got: {p4}"
    );
    assert!(
        eps[3].backdrop_url.as_deref().unwrap().contains("/Items/s1/Images/Backdrop"),
        "backdrop_url keeps series backdrop fallback"
    );
}

#[tokio::test]
async fn emby_favorite_query_includes_episodes_and_maps_timestamps() {
    let captured = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_c = Arc::clone(&captured);
    let base = spawn_router(move |req| {
        if let Ok(mut list) = captured_c.lock() {
            list.push(req.to_string());
        }
        if req.starts_with("GET /Users/u1/Items?") {
            return (
                200,
                r#"{"Items":[
                    {"Id":"ep-fav","Name":"多虑者鲜决。I","Type":"Episode","SeriesId":"s1","SeriesName":"魔法使的新娘","ParentIndexNumber":2,"IndexNumber":9,"DateCreated":"2026-05-01T10:00:00Z","PremiereDate":"2023-06-01T00:00:00Z","ImageTags":{"Primary":"ep-p1"},"UserData":{"IsFavorite":true,"LastPlayedDate":"2026-12-20T21:30:00Z"}}
                ],"TotalRecordCount":1}"#.into(),
            );
        }
        (404, "{}".into())
    })
    .await;

    let pool = HttpClientPool::new();
    let srv = mock_server("emby-fav", "Emby Fav", ProviderKind::Emby, base.clone());
    let emby = EmbyProvider::new(srv, base, Some("r1".into()), pool);
    let paged = emby
        .query_items(&beaver_core::ItemQuery {
            only_favorite: true,
            limit: 200,
            ..Default::default()
        })
        .await
        .unwrap();

    assert_eq!(paged.items.len(), 1);
    let ep = &paged.items[0];
    assert_eq!(ep.kind, beaver_core::MediaKind::Episode);
    assert_eq!(ep.date_created.as_deref(), Some("2026-05-01T10:00:00Z"));
    assert_eq!(ep.premiere_date.as_deref(), Some("2023-06-01T00:00:00Z"));
    assert_eq!(ep.last_played_at.as_deref(), Some("2026-12-20T21:30:00Z"));

    let reqs = captured.lock().unwrap();
    let req = reqs.last().expect("expected favorite query request");
    assert!(req.contains("IncludeItemTypes=Movie,Series,Episode"), "got: {req}");
    assert!(req.contains("DateCreated"), "got: {req}");
    assert!(req.contains("Filters=IsFavorite"), "got: {req}");
}
