use super::*;

fn dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("toxi-h-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The one thing `static_handler` exists for: being registered on a
/// route. `Handler` needs `Clone`, so the returned closure has to say
/// it is one.
#[tokio::test]
async fn the_handler_can_be_registered_on_a_route() {
    let dir = dir("route");
    std::fs::write(dir.join("app.css"), "body{color:red}").unwrap();

    // static_handler takes no prefix, so it is mounted at the root
    // and the request path is the path under it.
    let mut router = toxi_core::Router::new();
    router.get("/*path", static_handler(dir.to_string_lossy().to_string()));

    let req = http::Request::builder()
        .uri("/app.css")
        .body(toxi_core::types::Body::empty())
        .unwrap();
    let res = router.handle(req).await.expect("handled");
    assert_eq!(res.status(), http::StatusCode::OK);

    let body = http_body_util::BodyExt::collect(res.into_inner().into_body())
        .await
        .unwrap()
        .to_bytes();
    assert_eq!(&body[..], b"body{color:red}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A configured `StaticFiles` can be registered too, cache and all.
#[tokio::test]
async fn a_configured_instance_can_be_registered() {
    let dir = dir("configured");
    std::fs::write(dir.join("x.js"), "1").unwrap();

    let mut router = toxi_core::Router::new();
    router.get(
        "/s/*path",
        handler_for(
            StaticFiles::new(dir.to_string_lossy().to_string(), Some("/s".into()))
                .with_cache_control("public, max-age=31536000, immutable"),
        ),
    );

    let req = http::Request::builder()
        .uri("/s/x.js")
        .body(toxi_core::types::Body::empty())
        .unwrap();
    let res = router.handle(req).await.expect("handled");
    assert_eq!(
        res.headers().get(http::header::CACHE_CONTROL).unwrap(),
        "public, max-age=31536000, immutable"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// The handler holds one cache for the life of the route. Rebuilding
/// it per request would mean it never holds anything.
#[tokio::test]
async fn the_cache_outlives_a_single_request() {
    let dir = dir("sharedcache");
    std::fs::write(dir.join("a.txt"), "cached").unwrap();
    // Old enough for the cache to trust the mtime.
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(dir.join("a.txt"))
        .unwrap();
    file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(10))
        .unwrap();
    drop(file);

    let files = Arc::new(StaticFiles::new(dir.to_string_lossy().to_string(), None));
    let handler = {
        let files = files.clone();
        move |req: ToxiRequest| {
            let files = files.clone();
            async move { files.serve(req).await }
        }
    };

    for _ in 0..3 {
        let req = http::Request::builder()
            .uri("/a.txt")
            .body(toxi_core::types::Body::empty())
            .unwrap();
        handler(req).await.unwrap();
    }

    assert!(
        files.cache.read().unwrap().bytes > 0,
        "nothing was retained between requests"
    );
    std::fs::remove_dir_all(&dir).ok();
}
