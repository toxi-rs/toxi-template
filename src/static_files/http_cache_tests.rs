use super::*;
use http::{header, StatusCode};

fn dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("toxi-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn get(path: &str, headers: &[(&str, &str)]) -> ToxiRequest {
    let mut builder = http::Request::builder().uri(path);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    builder.body(toxi_core::types::Body::empty()).unwrap()
}

async fn body_of(res: ToxiResponse) -> Vec<u8> {
    http_body_util::BodyExt::collect(res.into_inner().into_body())
        .await
        .unwrap()
        .to_bytes()
        .to_vec()
}

/// Without validators a browser has no way to ask "is this still the
/// one I have", so it downloads every asset on every page load.
#[tokio::test]
async fn a_served_file_carries_its_validators() {
    let dir = dir("validators");
    std::fs::write(dir.join("app.css"), "body{}").unwrap();
    let files = StaticFiles::new(dir.to_string_lossy().to_string(), None);

    let res = files.serve(get("/app.css", &[])).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(res.headers().get(header::ETAG).is_some(), "no ETag");
    assert!(
        res.headers().get(header::LAST_MODIFIED).is_some(),
        "no Last-Modified"
    );
    assert!(
        res.headers().get(header::CACHE_CONTROL).is_some(),
        "no Cache-Control"
    );
    assert_eq!(
        res.headers().get(header::ACCEPT_RANGES).unwrap(),
        "bytes",
        "no Accept-Ranges"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn a_matching_etag_is_answered_304_with_no_body() {
    let dir = dir("inm");
    std::fs::write(dir.join("app.js"), "console.log(1)").unwrap();
    let files = StaticFiles::new(dir.to_string_lossy().to_string(), None);

    let first = files.serve(get("/app.js", &[])).await.unwrap();
    let etag = first.headers().get(header::ETAG).unwrap().to_str().unwrap().to_string();

    let second = files
        .serve(get("/app.js", &[("if-none-match", &etag)]))
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::NOT_MODIFIED);
    assert!(body_of(second).await.is_empty(), "a 304 carried a body");
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn a_matching_date_is_answered_304() {
    let dir = dir("ims");
    std::fs::write(dir.join("a.txt"), "hello").unwrap();
    let files = StaticFiles::new(dir.to_string_lossy().to_string(), None);

    let first = files.serve(get("/a.txt", &[])).await.unwrap();
    let date = first
        .headers()
        .get(header::LAST_MODIFIED)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();

    let second = files
        .serve(get("/a.txt", &[("if-modified-since", &date)]))
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::NOT_MODIFIED);
    std::fs::remove_dir_all(&dir).ok();
}

/// `Range: bytes=0-49` must be 206 with those 50 bytes and a
/// Content-Range, not 200 with the whole file.
#[tokio::test]
async fn a_range_request_gets_the_slice_it_asked_for() {
    let dir = dir("range");
    let payload: Vec<u8> = (0..200u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(dir.join("big.bin"), &payload).unwrap();
    let files = StaticFiles::new(dir.to_string_lossy().to_string(), None);

    let res = files
        .serve(get("/big.bin", &[("range", "bytes=0-49")]))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        res.headers().get(header::CONTENT_RANGE).unwrap(),
        "bytes 0-49/200"
    );
    assert_eq!(res.headers().get(header::CONTENT_LENGTH).unwrap(), "50");
    assert_eq!(body_of(res).await, payload[0..50]);

    let tail = files
        .serve(get("/big.bin", &[("range", "bytes=-10")]))
        .await
        .unwrap();
    assert_eq!(tail.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        tail.headers().get(header::CONTENT_RANGE).unwrap(),
        "bytes 190-199/200"
    );
    assert_eq!(body_of(tail).await, payload[190..200]);
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn a_range_past_the_end_is_416_with_the_real_length() {
    let dir = dir("range416");
    std::fs::write(dir.join("small.bin"), vec![0u8; 10]).unwrap();
    let files = StaticFiles::new(dir.to_string_lossy().to_string(), None);

    let res = files
        .serve(get("/small.bin", &[("range", "bytes=100-200")]))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(res.headers().get(header::CONTENT_RANGE).unwrap(), "bytes */10");
    std::fs::remove_dir_all(&dir).ok();
}

/// A stale `If-Range` means the client holds a different version, so
/// it gets the whole thing rather than a slice of something else.
#[tokio::test]
async fn a_stale_if_range_gets_the_whole_file() {
    let dir = dir("ifrange");
    std::fs::write(dir.join("c.txt"), "0123456789").unwrap();
    let files = StaticFiles::new(dir.to_string_lossy().to_string(), None);

    let res = files
        .serve(get(
            "/c.txt",
            &[("range", "bytes=0-4"), ("if-range", "\"not-this-one\"")],
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_of(res).await, b"0123456789");
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn cache_control_is_the_callers_to_set() {
    let dir = dir("cc");
    std::fs::write(dir.join("hash.abc123.js"), "x").unwrap();
    let files = StaticFiles::new(dir.to_string_lossy().to_string(), None)
        .with_cache_control("public, max-age=31536000, immutable");

    let res = files.serve(get("/hash.abc123.js", &[])).await.unwrap();
    assert_eq!(
        res.headers().get(header::CACHE_CONTROL).unwrap(),
        "public, max-age=31536000, immutable"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// Validators have to survive the in-memory cache, or a warm file
/// stops revalidating and starts being re-downloaded again.
#[tokio::test]
async fn a_cached_file_still_answers_304() {
    let dir = dir("warm");
    std::fs::write(dir.join("warm.txt"), "warm").unwrap();
    // Old enough that the cache trusts its mtime.
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(10);
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(dir.join("warm.txt"))
        .unwrap();
    file.set_modified(old).unwrap();
    drop(file);

    let files = StaticFiles::new(dir.to_string_lossy().to_string(), None);
    let first = files.serve(get("/warm.txt", &[])).await.unwrap();
    let etag = first.headers().get(header::ETAG).unwrap().to_str().unwrap().to_string();

    // Second call comes out of the cache.
    let second = files
        .serve(get("/warm.txt", &[("if-none-match", &etag)]))
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::NOT_MODIFIED);
    std::fs::remove_dir_all(&dir).ok();
}
