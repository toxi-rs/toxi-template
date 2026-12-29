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


mod mime;
mod respond;

use mime::content_type_for;
#[cfg(test)]
use respond::accepts;

#[cfg(test)]
mod wasm_tests;
#[cfg(test)]
mod cache_tests;
#[cfg(test)]
mod http_cache_tests;
#[cfg(test)]
mod handler_tests;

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
