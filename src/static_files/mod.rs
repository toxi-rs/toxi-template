use toxi_core::{ToxiRequest, ToxiResponse, Error, Result};

/// Validators, conditional requests and byte ranges.
pub mod caching;

pub use caching::DEFAULT_CACHE_CONTROL;
use caching::{Requested, Validators};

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

#[cfg(test)]
#[path = "precompressed_tests.rs"]
mod precompressed_tests;

/// Configuration for static file serving
#[derive(Clone)]
pub struct StaticFiles {
    root: String,
    url_prefix: Option<String>,
    max_cached_file_size: u64,
    cache_budget: u64,
    cache: Arc<RwLock<Cache>>,
    clock: Arc<AtomicU64>,
    cache_control: Arc<str>,
    precompressed: bool,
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
            cache_control: Arc::from(DEFAULT_CACHE_CONTROL),
            precompressed: false,
        }
    }

    /// Send `app.js.br` when the client takes brotli and that file is there.
    ///
    /// A build step that writes `.br` and `.gz` beside each asset has already
    /// paid for the compression, so this costs one `stat` and puts a quarter
    /// of the bytes on the wire. Off by default: a directory without the
    /// siblings gains a stat per request and nothing else.
    ///
    /// The `Content-Type` still comes from the name that was asked for, the
    /// coding goes out in `Content-Encoding`, and every response carries
    /// `Vary: Accept-Encoding` so a shared cache cannot hand the compressed
    /// copy to a client that did not ask for it.
    ///
    /// ```rust
    /// use toxi_template::static_files::StaticFiles;
    ///
    /// let files = StaticFiles::new("dist/assets", Some("/assets".into()))
    ///     .with_precompressed();
    /// # let _ = files;
    /// ```
    pub fn with_precompressed(mut self) -> Self {
        self.precompressed = true;
        self
    }

    /// The `Cache-Control` served with every file.
    ///
    /// The default revalidates, which is right for a URL whose contents can
    /// change under it. Assets with the content hash in the filename cannot,
    /// so they can be given a year and never asked about again:
    ///
    /// ```rust
    /// use toxi_template::static_files::StaticFiles;
    ///
    /// let files = StaticFiles::new("dist/assets", Some("/assets".into()))
    ///     .with_cache_control("public, max-age=31536000, immutable");
    /// # let _ = files;
    /// ```
    pub fn with_cache_control(mut self, value: impl Into<String>) -> Self {
        self.cache_control = Arc::from(value.into().as_str());
        self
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

        // Borrowed, not cloned: a HeaderMap clone is an allocation and a
        // copy of every header on a path that otherwise has neither.
        let request_headers = req.headers();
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

        // One stat against a full disk read: serve from memory when the
        // file is cached and unchanged. A concurrent edit changes mtime
        // or length, which fails the check below and re-reads from disk,
        // so stale entries heal on the next hit.
        //
        // Taken with the blocking `std` call rather than `tokio::fs`. This
        // is a statx against a dentry the last request warmed, a few hundred
        // nanoseconds, and the hop to the blocking pool and back costs more
        // than the syscall does. The read below still goes to the pool,
        // because that one can touch the disk.
        let mut meta = std::fs::metadata(&full_path).ok();

        // Check if path is a directory, if so try index.html
        let full_path = if meta.as_ref().is_some_and(|m| m.is_dir()) {
            let index = full_path.join("index.html");
            meta = std::fs::metadata(&index).ok();
            index
        } else {
            full_path
        };

        // The type follows the name that was asked for, so `app.js.br` is
        // still javascript.
        let content_type = content_type_for(&full_path);

        // A precompressed sibling is this file with the work already done.
        let (full_path, meta, encoding) = match self.variant(&full_path, request_headers) {
            Some((path, variant_meta, coding)) => (path, Some(variant_meta), Some(coding)),
            None => (full_path, meta, None),
        };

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
                        return self.respond(
                            entry.content,
                            entry.content_type,
                            Validators { len: entry.len, modified: entry.modified },
                            request_headers,
                            encoding,
                        );
                    }
                }
            }
        }

        // Read file asynchronously as bytes
        match tokio::fs::read(&full_path).await {
            Ok(content) => {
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
                let validators = Validators {
                    len: bytes.len() as u64,
                    modified: meta.as_ref().and_then(|m| m.modified().ok()),
                };
                self.respond(bytes, content_type, validators, request_headers, encoding)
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

impl StaticFiles {
    /// Turn file bytes into a response, honouring whatever the request
    /// already knows: a validator that still matches is answered 304 with
    /// no body at all, and a range is answered 206 with the slice.
    fn respond(
        &self,
        content: bytes::Bytes,
        content_type: &'static str,
        validators: Validators,
        request: &http::HeaderMap,
        encoding: Option<&'static str>,
    ) -> Result<ToxiResponse> {
        use hyper::{Response, header};
        use http::StatusCode;

        // Which representation went out is part of what a shared cache has
        // to key on, so it is said on the 304 as well as the 200.
        let vary = |headers: &mut http::HeaderMap| {
            if self.precompressed {
                headers.insert(
                    header::VARY,
                    http::HeaderValue::from_static("Accept-Encoding"),
                );
            }
            if let Some(coding) = encoding {
                headers.insert(
                    header::CONTENT_ENCODING,
                    http::HeaderValue::from_static(coding),
                );
            }
        };

        if caching::is_unchanged(request, &validators) {
            let mut res = Response::builder()
                .status(StatusCode::NOT_MODIFIED)
                .header(header::SERVER, SERVER_HEADER)
                .body(toxi_core::types::Body::empty())
                .map_err(build_failed)?;
            validators.apply(res.headers_mut(), &self.cache_control);
            vary(res.headers_mut());
            return Ok(ToxiResponse::new(res));
        }

        let total = validators.len;
        let wanted = if caching::range_is_current(request, &validators) {
            caching::parse_range(request, total)
        } else {
            Requested::Whole
        };

        let (status, body, content_range) = match wanted {
            Requested::Whole => (StatusCode::OK, content, None),
            Requested::Unsatisfiable => {
                let (status, range) = caching::unsatisfiable_range(total);
                (status, bytes::Bytes::new(), Some(range))
            }
            Requested::Slice { start, end } => {
                // The slice shares the buffer; no copy.
                let slice = content.slice(start as usize..=end as usize);
                (
                    StatusCode::PARTIAL_CONTENT,
                    slice,
                    Some(caching::content_range(start, end, total)),
                )
            }
        };

        let mut res = Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, content_type)
            .header(header::CONTENT_LENGTH, body.len())
            .header(header::SERVER, SERVER_HEADER)
            .body(toxi_core::types::Body::from(body))
            .map_err(build_failed)?;
        validators.apply(res.headers_mut(), &self.cache_control);
        vary(res.headers_mut());
        if let Some(range) = content_range {
            res.headers_mut().insert(header::CONTENT_RANGE, range);
        }

        Ok(ToxiResponse::new(res))
    }

    /// The precompressed sibling to send instead of the file itself.
    ///
    /// Existence decides it, the way every other server that does this
    /// decides it: a build step that writes a `.br` larger than its source
    /// has a bug of its own, and stat-ing both to find out costs the request
    /// a syscall on every hit.
    fn variant(
        &self,
        path: &Path,
        request: &http::HeaderMap,
    ) -> Option<(PathBuf, std::fs::Metadata, &'static str)> {
        if !self.precompressed {
            return None;
        }
        let accept = request.get(http::header::ACCEPT_ENCODING)?.to_str().ok()?;
        for (coding, suffix) in [("br", ".br"), ("gzip", ".gz")] {
            if !accepts(accept, coding) {
                continue;
            }
            let mut name = path.as_os_str().to_os_string();
            name.push(suffix);
            let candidate = PathBuf::from(name);
            match std::fs::metadata(&candidate) {
                Ok(meta) if meta.is_file() => return Some((candidate, meta, coding)),
                _ => {}
            }
        }
        None
    }
}

/// Whether an `Accept-Encoding` header takes this coding.
///
/// Enough of RFC 9110 to be right about the headers browsers send: the name
/// or `*`, and `q=0` means no however it is spelled.
fn accepts(header: &str, coding: &str) -> bool {
    let mut wildcard = None;
    for part in header.split(',') {
        let mut fields = part.split(';');
        let Some(name) = fields.next().map(str::trim) else {
            continue;
        };
        let wanted = !fields.any(|param| {
            let param = param.trim();
            param
                .strip_prefix("q=")
                .is_some_and(|q| q.parse::<f32>().is_ok_and(|q| q <= 0.0))
        });
        if name.eq_ignore_ascii_case(coding) {
            return wanted;
        }
        if name == "*" {
            wildcard = Some(wanted);
        }
    }
    wildcard.unwrap_or(false)
}

fn build_failed(e: http::Error) -> Error {
    Error::InternalServerError(format!("Failed to build response: {e}"))
}

/// A handler serving a directory, ready to register on a route.
///
/// The cache lives in the handler, so it is built once here and shared by
/// every request the route answers.
///
/// No URL prefix is stripped, so the request path is taken as the path
/// under `root`. Mount it at the root, or use [`handler_for`] with a
/// [`StaticFiles`] that knows its prefix.
///
/// ```rust,no_run
/// use toxi_core::Router;
/// use toxi_template::static_handler;
///
/// let mut router = Router::new();
/// router.get("/*path", static_handler("public"));
/// ```
pub fn static_handler(
    root: impl Into<String>,
) -> impl Fn(ToxiRequest) -> Pin<Box<dyn Future<Output = Result<ToxiResponse>> + Send>>
       + Clone
       + Send
       + Sync
       + 'static {
    handler_for(StaticFiles::new(root.into(), None))
}

/// The same, for a [`StaticFiles`] you have configured yourself.
///
/// ```rust,no_run
/// use toxi_core::Router;
/// use toxi_template::static_files::{handler_for, StaticFiles};
///
/// let mut router = Router::new();
/// router.get(
///     "/assets/*path",
///     handler_for(
///         StaticFiles::new("dist/assets", Some("/assets".into()))
///             .with_cache_control("public, max-age=31536000, immutable"),
///     ),
/// );
/// ```
pub fn handler_for(
    files: StaticFiles,
) -> impl Fn(ToxiRequest) -> Pin<Box<dyn Future<Output = Result<ToxiResponse>> + Send>>
       + Clone
       + Send
       + Sync
       + 'static {
    let files = Arc::new(files);

    move |req| {
        let files = files.clone();
        Box::pin(async move { files.serve(req).await })
    }
}

/// Serve the "public" directory, relative to its root.
///
/// A request for `/style.css` serves `public/style.css`. The cache is
/// shared by every call, so it survives from one request to the next.
/// Prefer [`static_handler`] where the directory is not `public`.
pub async fn serve_static(req: ToxiRequest) -> Result<ToxiResponse> {
    static PUBLIC: std::sync::OnceLock<StaticFiles> = std::sync::OnceLock::new();
    PUBLIC
        .get_or_init(|| StaticFiles::new("public", None))
        .serve(req)
        .await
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

#[cfg(test)]
mod http_cache_tests {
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
}

#[cfg(test)]
mod handler_tests {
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
}

