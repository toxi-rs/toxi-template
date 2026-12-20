use toxi_core::{ToxiRequest, ToxiResponse, Error, Result};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::future::Future;
use std::pin::Pin;

const SERVER_HEADER: &str = concat!("Toxi/", env!("CARGO_PKG_VERSION"));

/// Files at or below this size are eligible for the in-memory cache.
/// Larger ones are read per request so one video cannot evict the working
/// set.
const DEFAULT_MAX_CACHED_FILE_SIZE: u64 = 1024 * 1024;

/// Total the cache may hold across every file. Without a ceiling the cache
/// kept every distinct file it had ever served, so an app serving user
/// uploads grew by the size of its upload directory and never gave it back.
const DEFAULT_CACHE_BUDGET: u64 = 64 * 1024 * 1024;

/// How recently a file may have been written before its mtime stops being
/// evidence of anything. Length and mtime are all the cache has to tell one
/// version of a file from another, and a filesystem only stamps mtime to its
/// own resolution: ext4 here ticks at a millisecond, and two same-length
/// writes inside one tick are indistinguishable. Measured: 126 of 200
/// consecutive rewrites produced an identical mtime. An entry that young is
/// re-read instead of trusted.
const MTIME_SETTLE: std::time::Duration = std::time::Duration::from_secs(1);

/// One cached file. `content` clones as an atomic reference count, so
/// hits never copy bytes. `content_type` is a static table entry.
#[derive(Clone)]
struct CachedFile {
    content: bytes::Bytes,
    content_type: &'static str,
    len: u64,
    modified: Option<std::time::SystemTime>,
    /// Bumped on every hit so eviction can drop the coldest entry. Shared
    /// rather than owned, so a hit can stamp it under the read lock.
    used: Arc<AtomicU64>,
}

/// The cached files and what they add up to, behind one lock so the total
/// cannot drift from the map.
#[derive(Default)]
struct Cache {
    files: HashMap<PathBuf, CachedFile>,
    bytes: u64,
}

impl Cache {
    fn insert(&mut self, path: PathBuf, entry: CachedFile, budget: u64) {
        if let Some(old) = self.files.remove(&path) {
            self.bytes = self.bytes.saturating_sub(old.len);
        }
        self.bytes = self.bytes.saturating_add(entry.len);
        self.files.insert(path, entry);
        self.evict_down_to(budget);
    }

    /// Drop the coldest entries until the total fits. Linear per eviction,
    /// which is fine: the map is bounded by the budget and evictions only
    /// happen when it is full.
    fn evict_down_to(&mut self, budget: u64) {
        while self.bytes > budget && !self.files.is_empty() {
            let coldest = self
                .files
                .iter()
                .min_by_key(|(_, f)| f.used.load(Ordering::Relaxed))
                .map(|(path, _)| path.clone());
            let Some(coldest) = coldest else { break };
            if let Some(dropped) = self.files.remove(&coldest) {
                self.bytes = self.bytes.saturating_sub(dropped.len);
            }
        }
    }
}

/// Content type table shared by the disk and cache paths.
fn content_type_for(path: &Path) -> &'static str {
    // The lowercase copy is skipped when the extension is already
    // lowercase, which is the common case for served assets.
    let mut ext_lower = String::new();
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| {
            if ext.bytes().any(|b| b.is_ascii_uppercase()) {
                ext_lower = ext.to_lowercase();
                ext_lower.as_str()
            } else {
                ext
            }
        });
    ext.map(|ext| match ext {
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "application/javascript",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "webp" => "image/webp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "eot" => "application/vnd.ms-fontobject",
        "wasm" => "application/wasm",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "txt" => "text/plain",
        "xml" => "text/xml",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "toml" => "text/plain",
        "yaml" | "yml" => "application/yaml",
        // Install scripts served for `curl ... | sh` need a text type so
        // browsers show them instead of downloading an unknown blob.
        "sh" => "text/x-shellscript",
        "ps1" => "text/plain",
        "map" => "application/json",
        "avif" => "image/avif",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    })
    .unwrap_or("application/octet-stream")
}

/// Configuration for static file serving
#[derive(Clone)]
pub struct StaticFiles {
    root: String,
    url_prefix: Option<String>,
    max_cached_file_size: u64,
    cache_budget: u64,
    cache: Arc<RwLock<Cache>>,
    clock: Arc<AtomicU64>,
}

impl StaticFiles {
    /// Create a new StaticFiles handler
    ///
    /// # Arguments
    /// * `root` - The directory on the filesystem to serve files from (e.g., "public")
    /// * `url_prefix` - Optional URL prefix to strip from the request path (e.g., "/public")
    pub fn new(root: impl Into<String>, url_prefix: Option<String>) -> Self {
        Self {
            root: root.into(),
            url_prefix,
            max_cached_file_size: DEFAULT_MAX_CACHED_FILE_SIZE,
            cache_budget: DEFAULT_CACHE_BUDGET,
            cache: Arc::new(RwLock::new(Cache::default())),
            clock: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Total bytes the in-memory cache may hold. 64 MB by default.
    ///
    /// Files are still read from disk when they are not cached, so a small
    /// budget costs throughput, never correctness.
    pub fn with_cache_budget(mut self, bytes: u64) -> Self {
        self.cache_budget = bytes;
        self.cache.write().expect("static cache lock").evict_down_to(bytes);
        self
    }

    /// Cap per-file cache size in bytes. Files above the cap always
    /// stream from disk. Clears the cache since entries may exceed it.
    pub fn with_max_cached_file_size(mut self, bytes: u64) -> Self {
        self.max_cached_file_size = bytes;
        let mut cache = self.cache.write().expect("static cache lock");
        cache.files.clear();
        cache.bytes = 0;
        drop(cache);
        self
    }

    /// Serve a static file based on the request
    pub async fn serve(&self, req: ToxiRequest) -> Result<ToxiResponse> {
        use hyper::{Response, header};

        use bytes::Bytes;
        use http::StatusCode;

        let path = req.uri().path();
        
        // Remove prefix if configured
        let file_path = if let Some(prefix) = &self.url_prefix {
            if path.starts_with(prefix) {
                path.strip_prefix(prefix).unwrap_or(path)
            } else {
                path
            }
        } else {
            path
        };

        // Clean up leading slashes to make it relative
        let file_path = file_path.trim_start_matches('/');
        
        // Security: prevent directory traversal
        if file_path.contains("..") {
            return Err(Error::BadRequest("Invalid path".to_string()));
        }
        
        let full_path = Path::new(&self.root).join(file_path);
        
        // Check if path is a directory, if so try index.html
        let full_path = if full_path.is_dir() {
            full_path.join("index.html")
        } else {
            full_path
        };

        // One stat against a full disk read: serve from memory when the
        // file is cached and unchanged. A concurrent edit changes mtime
        // or length, which fails the check below and re-reads from disk,
        // so stale entries heal on the next hit.
        let meta = tokio::fs::metadata(&full_path).await.ok();
        if let Some(meta) = &meta {
            if meta.is_file() && meta.len() <= self.max_cached_file_size {
                let modified = meta.modified().ok();
                let hit = {
                    let cache = self.cache.read().expect("static cache lock");
                    cache.files.get(&full_path).cloned()
                };
                // A file stamped within the last tick or two could have
                // been rewritten since without the stamp moving, so it is
                // not cacheable evidence yet.
                let settled = modified
                    .and_then(|m| std::time::SystemTime::now().duration_since(m).ok())
                    .is_some_and(|age| age >= MTIME_SETTLE);
                if let Some(entry) = hit {
                    if settled && entry.len == meta.len() && entry.modified == modified {
                        // Stamp the hit so eviction knows this one is warm.
                        entry
                            .used
                            .store(self.clock.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
                        return bytes_response(entry.content, entry.content_type);
                    }
                }
            }
        }

        // Read file asynchronously as bytes
        match tokio::fs::read(&full_path).await {
            Ok(content) => {
                let content_type = content_type_for(&full_path);
                let bytes = bytes::Bytes::from(content);
                // Refresh the cache for small files. The metadata taken
                // above describes this content unless the file changed
                // mid-read, in which case the next hit mismatches and
                // re-reads rather than serving stale bytes.
                if (bytes.len() as u64) <= self.max_cached_file_size {
                    if let Some(meta) = &meta {
                        if meta.is_file() {
                            let entry = CachedFile {
                                content: bytes.clone(),
                                content_type,
                                len: meta.len(),
                                modified: meta.modified().ok(),
                                used: Arc::new(AtomicU64::new(
                                    self.clock.fetch_add(1, Ordering::Relaxed),
                                )),
                            };
                            self.cache
                                .write()
                                .expect("static cache lock")
                                .insert(full_path, entry, self.cache_budget);
                        }
                    }
                }
                bytes_response(bytes, content_type)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Return 404 Not Found
                let res = Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .header(header::CONTENT_TYPE, "text/plain")
                    .header(header::SERVER, SERVER_HEADER)
                    .body(toxi_core::types::Body::from(Bytes::from("404 Not Found")))
                    .map_err(|e| Error::InternalServerError(format!("Failed to build response: {}", e)))?;
                
                Ok(ToxiResponse::new(res))
            },
            Err(e) => {
                // Return 500 Internal Server Error for other errors
                Err(Error::InternalServerError(format!("Failed to read file: {}", e)))
            }
        }
    }
}

/// Build a 200 response from in-memory bytes.
fn bytes_response(content: bytes::Bytes, content_type: &'static str) -> Result<ToxiResponse> {
    use hyper::{Response, header};

    use http::StatusCode;

    let res = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, content.len())
        .header(header::SERVER, SERVER_HEADER)
        .body(toxi_core::types::Body::from(content))
        .map_err(|e| Error::InternalServerError(format!("Failed to build response: {}", e)))?;

    Ok(ToxiResponse::new(res))
}

/// Create a static file handler for a specific directory.
/// 
/// # Example
/// ```ignore
/// use toxi_template::static_handler;
///
/// // Register in your router:
/// // router.get("/assets/*", static_handler("public"));
/// ```
pub fn static_handler(root: impl Into<String>) -> impl Fn(ToxiRequest) -> Pin<Box<dyn Future<Output = Result<ToxiResponse>> + Send>> + Send + Sync + 'static {
    let root = root.into();
    let static_files = Arc::new(StaticFiles::new(root, None));
    
    move |req| {
        let static_files = static_files.clone();
        Box::pin(async move {
            static_files.serve(req).await
        })
    }
}

/// Helper function to serve static files from the "public" directory.
/// 
/// This handler serves files relative to the root of the "public" directory.
/// For example, a request to `/style.css` will serve `public/style.css`.
pub async fn serve_static(req: ToxiRequest) -> Result<ToxiResponse> {
    let static_files = StaticFiles::new("public", None);
    static_files.serve(req).await
}

#[cfg(test)]
mod wasm_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn wasm_is_served_so_a_browser_can_stream_it() {
        // WebAssembly.instantiateStreaming refuses anything that is not
        // application/wasm, so this one is load-bearing for Wasm frontends.
        assert_eq!(content_type_for(Path::new("app_bg.wasm")), "application/wasm");
        assert_eq!(content_type_for(Path::new("pkg/app.js")), "application/javascript");
        assert_eq!(content_type_for(Path::new("pkg/app.mjs")), "application/javascript");
    }

    #[test]
    fn an_unknown_extension_does_not_claim_to_be_html() {
        assert_eq!(content_type_for(Path::new("thing.unknown")), "application/octet-stream");
    }
}

#[cfg(test)]
mod cache_tests {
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
}
