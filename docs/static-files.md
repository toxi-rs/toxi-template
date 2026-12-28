# Static files

`StaticFiles` serves a folder over HTTP. It sets content types and caching
headers, answers conditional requests with 304, supports byte ranges, and
keeps small files in memory.

## Serve a folder

```rust,no_run
use toxi_core::Router;
use toxi_template::static_handler;

let mut router = Router::new();
router.get("/*path", static_handler("public"));
```

A request for `/css/app.css` serves `public/css/app.css`. Build the
handler once, as here; its memory cache is shared by every request on that
route.

## Serve under a prefix

Build a `StaticFiles` and wrap it with `handler_for`. The second argument
to `StaticFiles::new` is the URL prefix to remove before looking up the
file.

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

`serve_static` is a ready-made handler for the `public` folder, the same as
`static_handler("public")`.

## Caching headers

Every response has `ETag`, `Last-Modified`, `Cache-Control` and
`Accept-Ranges`. A request with a matching `If-None-Match` or
`If-Modified-Since` gets `304 Not Modified` with no body.

The default `Cache-Control` is `public, max-age=0, must-revalidate`
(`DEFAULT_CACHE_CONTROL`): browsers keep the file but check it is current
each time. For files with a content hash in the name, which never change,
allow long caching:

```rust
use toxi_template::static_files::StaticFiles;

let files = StaticFiles::new("dist/assets", Some("/assets".to_string()))
    .with_cache_control("public, max-age=31536000, immutable");
# let _ = files;
```

## Byte ranges

- `Range: bytes=0-49` returns `206 Partial Content` with `Content-Range`.
- Open ranges (`bytes=100-`) and suffix ranges (`bytes=-500`) work.
- An end past the file is cut to the file's end.
- A range entirely outside the file returns `416` with
  `Content-Range: bytes */<len>`.
- With `If-Range`, a client holding an older version gets the whole file.
- A malformed `Range` header is ignored and the whole file is sent.

## Memory cache

Files up to 1 MiB are kept in memory, up to 64 MB in total by default. The
least recently used files are dropped when the limit is reached. Other
files are read from disk. Change the limits like this:

```rust
use toxi_template::static_files::StaticFiles;

let files = StaticFiles::new("public", None)
    .with_cache_budget(16 * 1024 * 1024)
    .with_max_cached_file_size(256 * 1024);
# let _ = files;
```

Files changed on disk are noticed on the next request.

## Precompressed files

If your build writes `app.js.br` and `app.js.gz` next to `app.js`, turn on
`with_precompressed` to send them to clients that accept those encodings:

```rust
use toxi_template::static_files::StaticFiles;

let files = StaticFiles::new("dist/assets", Some("/assets".into()))
    .with_precompressed();
# let _ = files;
```

Brotli is preferred, then gzip, then the original file. The response keeps
the original file's `Content-Type`, sets `Content-Encoding`, and adds
`Vary: Accept-Encoding`. It is off by default.

## Content types

The content type comes from the file extension, ignoring case. Common web
types are covered, including fonts, images, video and `.wasm`
(`application/wasm`).
