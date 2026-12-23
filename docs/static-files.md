# Static files

`StaticFiles` serves a directory over HTTP: content types, validators,
conditional requests, byte ranges, and a bounded in-memory cache in front
of the disk.

## Mounting it

```rust,no_run
use toxi_core::Router;
use toxi_template::static_handler;

let mut router = Router::new();
router.get("/*path", static_handler("public"));
```

`static_handler(root)` builds a handler around a `StaticFiles` with no URL
prefix, so the request path is taken as the path under `root`: a request
for `/css/app.css` serves `public/css/app.css`. The cache lives in the
handler, so it is built once here and shared by every request the route
answers.

For a directory mounted under a prefix, or one you want to configure, build
the `StaticFiles` yourself and wrap it with `handler_for`:

```rust,no_run
use toxi_core::Router;
use toxi_template::static_files::{handler_for, StaticFiles};

let mut router = Router::new();
router.get(
    "/assets/*path",
    handler_for(
        StaticFiles::new("dist/assets", Some("/assets".to_string()))
            .with_cache_control("public, max-age=31536000, immutable"),
    ),
);
```

The second argument to `StaticFiles::new` is the URL prefix to strip before
resolving the path under the root. `serve_static` is a bare handler
function that serves `public`, sharing one cache across every call through
a `OnceLock`; it is there for the scaffolded projects and
`static_handler("public")` is the same thing with the directory spelled
out.

## Caching headers

Every response carries an `ETag` and a `Last-Modified` derived from the
file's length and modification time, a `Cache-Control`, and
`Accept-Ranges`.

`Cache-Control` defaults to `DEFAULT_CACHE_CONTROL`, which is
`public, max-age=0, must-revalidate`. That is the right answer for a URL
whose contents can change under it: the browser keeps the bytes and asks
whether they are still good, and a matching `If-None-Match` or
`If-Modified-Since` gets a 304 with no body.

An asset with a content hash in its filename cannot change under its URL,
so it can be given a year and never asked about again:

```rust
use toxi_template::static_files::StaticFiles;

let files = StaticFiles::new("dist/assets", Some("/assets".to_string()))
    .with_cache_control("public, max-age=31536000, immutable");
# let _ = files;
```

## Ranges

`Range: bytes=0-49` is answered 206 with a correct `Content-Range`.
Open-ended (`bytes=100-`) and suffix (`bytes=-500`) ranges both work, and a
last byte past the end is clamped to the end of the file. A range naming
nothing inside the file is 416 with `Content-Range: bytes */<len>`.

`If-Range` guards the slice: a client holding a different version of the
file gets the whole representation rather than a slice of something it has
not seen. A `Range` header that does not parse is ignored and the whole
file is served, because a broken proxy should not be able to turn a working
asset into an error.

## The cache

Files at or below 1 MiB are eligible for an in-memory cache, so one large
video cannot evict the working set. The cache holds 64 MB in total by
default and evicts the coldest entry when the budget is reached. A file
that is not cached is read from disk, which costs throughput and never
correctness.

```rust
use toxi_template::static_files::StaticFiles;

let files = StaticFiles::new("public", None)
    .with_cache_budget(16 * 1024 * 1024)
    .with_max_cached_file_size(256 * 1024);
# let _ = files;
```

`with_cache_budget` evicts down to the new total immediately.
`with_max_cached_file_size` clears the cache, since existing entries may be
over the new cap.

Length and modification time are all the cache has to tell one version of a
file from another, and a filesystem only stamps mtime to its own
resolution: ext4 ticks at a millisecond, and two same-length writes inside
one tick are indistinguishable. An entry whose mtime is less than a second
old is re-read from disk rather than trusted.

## Precompressed siblings

A build step that writes `app.js.br` and `app.js.gz` beside `app.js` has
already paid for the compression. `with_precompressed` sends whichever of
those the client takes:

```rust
use toxi_template::static_files::StaticFiles;

let files = StaticFiles::new("dist/assets", Some("/assets".into()))
    .with_precompressed();
# let _ = files;
```

Brotli first, then gzip, then the file itself. `Content-Type` still comes
from the name that was asked for, so `app.js.br` is still javascript, the
coding goes out in `Content-Encoding`, and every response carries
`Vary: Accept-Encoding` so a shared cache cannot hand the compressed copy
to a client that refused it. `q=0` is a refusal however it is spelled, `*`
stands in for anything, and a named coding beats the wildcard.

Existence decides it. A build that writes a `.br` larger than its source
has a problem of its own, and stat-ing both files to find out would cost
every hit a syscall.

Off by default: a directory with no siblings in it would gain a stat per
request and nothing else.

## Content types

Chosen from the extension, case insensitively. `html`, `htm`, `css`, `js`,
`mjs`, `json`, `png`, `jpg`, `jpeg`, `gif`, `svg`, `ico`, `webp`, `woff`,
`woff2`, `ttf`, `otf`, `eot`, `wasm`, `mp4`, `webm` and the rest of the
table in `static_files`. `wasm` is `application/wasm`, which is what
`WebAssembly.instantiateStreaming` insists on.
