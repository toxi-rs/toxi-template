use super::*;

fn req(path: &str) -> ToxiRequest {
    http::Request::builder()
        .uri(path)
        .body(toxi_core::types::Body::empty())
        .unwrap()
}

/// Serving more distinct files than the budget must not grow without
/// bound. Before the budget existed this held every file for ever.
#[tokio::test]
async fn the_cache_stays_inside_its_budget() {
    let dir = std::env::temp_dir().join(format!("toxi-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let files = StaticFiles::new(dir.to_string_lossy().to_string(), None)
        .with_cache_budget(256 * 1024);

    let payload = vec![b'x'; 64 * 1024];
    for i in 0..40 {
        let name = format!("f{i}.bin");
        std::fs::write(dir.join(&name), &payload).unwrap();
        let res = files.serve(req(&format!("/{name}"))).await.unwrap();
        assert_eq!(res.status(), http::StatusCode::OK);
    }

    let held = files.cache.read().unwrap().bytes;
    assert!(
        held <= 256 * 1024,
        "cache holds {held} bytes against a 256 KiB budget"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// Eviction must not change what a request answers with.
#[tokio::test]
async fn an_evicted_file_is_still_served_correctly() {
    let dir = std::env::temp_dir().join(format!("toxi-evict-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let files = StaticFiles::new(dir.to_string_lossy().to_string(), None)
        .with_cache_budget(64 * 1024);

    std::fs::write(dir.join("first.txt"), "first contents").unwrap();
    files.serve(req("/first.txt")).await.unwrap();

    // Push it out with something far larger than the budget allows.
    for i in 0..8 {
        let name = format!("big{i}.bin");
        std::fs::write(dir.join(&name), vec![b'y'; 32 * 1024]).unwrap();
        files.serve(req(&format!("/{name}"))).await.unwrap();
    }

    let res = files.serve(req("/first.txt")).await.unwrap();
    let body = http_body_util::BodyExt::collect(res.into_inner().into_body())
        .await
        .unwrap()
        .to_bytes();
    assert_eq!(&body[..], b"first contents");
    std::fs::remove_dir_all(&dir).ok();
}

/// A file replaced on disk is still picked up, which is what the
/// per-request stat is for.
#[tokio::test]
async fn a_replaced_file_is_not_served_stale() {
    let dir = std::env::temp_dir().join(format!("toxi-swap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let files = StaticFiles::new(dir.to_string_lossy().to_string(), None);

    std::fs::write(dir.join("a.txt"), "before").unwrap();
    files.serve(req("/a.txt")).await.unwrap();
    std::fs::write(dir.join("a.txt"), "after!").unwrap();

    let res = files.serve(req("/a.txt")).await.unwrap();
    let body = http_body_util::BodyExt::collect(res.into_inner().into_body())
        .await
        .unwrap()
        .to_bytes();
    assert_eq!(&body[..], b"after!");
    std::fs::remove_dir_all(&dir).ok();
}
