//! What `with_precompressed` does with the siblings beside a file.

use super::*;
use http::{header, StatusCode};

fn dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("toxi-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn get(path: &str, accept: Option<&str>) -> ToxiRequest {
    let mut builder = http::Request::builder().uri(path);
    if let Some(accept) = accept {
        builder = builder.header(header::ACCEPT_ENCODING, accept);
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

fn with_siblings(tag: &str) -> PathBuf {
    let dir = dir(tag);
    std::fs::write(dir.join("app.js"), "the whole thing, uncompressed").unwrap();
    std::fs::write(dir.join("app.js.br"), "brotli").unwrap();
    std::fs::write(dir.join("app.js.gz"), "gzipped").unwrap();
    dir
}

#[test]
fn q_zero_is_a_refusal_however_it_is_spelled() {
    assert!(accepts("br, gzip", "br"));
    assert!(accepts("gzip, br;q=0.5", "br"));
    assert!(!accepts("br;q=0, gzip", "br"));
    assert!(!accepts("br;q=0.0", "br"));
    assert!(!accepts("gzip", "br"));
    assert!(accepts("*", "br"));
    assert!(!accepts("*;q=0", "br"));
    // a named coding beats the wildcard, in either order
    assert!(!accepts("*, br;q=0", "br"));
    assert!(!accepts("br;q=0, *", "br"));
    assert!(accepts("BR", "br"));
}

#[tokio::test]
async fn the_sibling_goes_out_with_the_original_content_type() {
    let dir = with_siblings("precomp-type");
    let files = StaticFiles::new(dir.to_string_lossy().to_string(), None).with_precompressed();

    let res = files
        .serve(get("/app.js", Some("br, gzip")))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers().get(header::CONTENT_ENCODING).unwrap(), "br");
    assert_eq!(
        res.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/javascript"
    );
    assert_eq!(res.headers().get(header::VARY).unwrap(), "Accept-Encoding");
    assert_eq!(body_of(res).await, b"brotli");
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn a_client_that_refuses_brotli_gets_the_gzip_or_the_file() {
    let dir = with_siblings("precomp-fallback");
    let files = StaticFiles::new(dir.to_string_lossy().to_string(), None).with_precompressed();

    let res = files
        .serve(get("/app.js", Some("br;q=0, gzip")))
        .await
        .unwrap();
    assert_eq!(res.headers().get(header::CONTENT_ENCODING).unwrap(), "gzip");
    assert_eq!(body_of(res).await, b"gzipped");

    let res = files.serve(get("/app.js", None)).await.unwrap();
    assert!(res.headers().get(header::CONTENT_ENCODING).is_none());
    // still said, because which representation went out depends on a
    // request header
    assert_eq!(res.headers().get(header::VARY).unwrap(), "Accept-Encoding");
    assert_eq!(body_of(res).await, b"the whole thing, uncompressed");
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn siblings_are_left_alone_unless_asked_for() {
    let dir = with_siblings("precomp-off");
    let files = StaticFiles::new(dir.to_string_lossy().to_string(), None);

    let res = files.serve(get("/app.js", Some("br, gzip"))).await.unwrap();
    assert!(res.headers().get(header::CONTENT_ENCODING).is_none());
    assert!(res.headers().get(header::VARY).is_none());
    assert_eq!(body_of(res).await, b"the whole thing, uncompressed");
    std::fs::remove_dir_all(&dir).ok();
}

/// The one a cache gets wrong: the sibling is rewritten under a warm
/// server and the next request has to carry the new bytes.
#[tokio::test]
async fn a_rewritten_sibling_is_picked_up() {
    let dir = with_siblings("precomp-rewrite");
    let files = StaticFiles::new(dir.to_string_lossy().to_string(), None).with_precompressed();

    for _ in 0..8 {
        let res = files.serve(get("/app.js", Some("br"))).await.unwrap();
        assert_eq!(body_of(res).await, b"brotli");
    }
    // same length, different bytes: only mtime tells them apart
    std::fs::write(dir.join("app.js.br"), "BROTLI").unwrap();
    let res = files.serve(get("/app.js", Some("br"))).await.unwrap();
    assert_eq!(body_of(res).await, b"BROTLI");
    std::fs::remove_dir_all(&dir).ok();
}

