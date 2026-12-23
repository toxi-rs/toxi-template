# Changelog: `toxi-template`

Per-crate history extracted from the monolith changelog
([toxi-rs/toxi-template](https://github.com/toxi-rs/toxi-template/blob/main/CHANGELOG.md)),
which remains the full documentation hub.

## 4.0.0 - 2026-12-18

### Added

- `StaticFiles` serves `ETag`, `Last-Modified`, `Cache-Control` and `Accept-Ranges`, and answers `If-None-Match` and `If-Modified-Since` with 304 and no body. A browser revalidates instead of re-downloading: every asset on every page load before, a conditional request with no body after.
- Byte ranges. `Range: bytes=0-49` is 206 with a correct `Content-Range`, open-ended and suffix ranges work, a last-byte past the end is clamped, and a range naming nothing inside the file is 416 with `Content-Range: bytes */<len>`. `If-Range` guards the slice, so a client holding a different version gets the whole representation. A malformed `Range` is ignored rather than refused, so a broken proxy cannot turn a working asset into an error.
- `StaticFiles::with_cache_control`, for assets whose filename carries a content hash and can be given a year.
- `StaticFiles::with_precompressed`, which sends the `.br` or `.gz` file sitting beside an asset when the client takes that coding. The build step has already paid for the compression, so the request costs one `stat` and puts a fraction of the bytes on the wire: over a mix of 20 typical web assets, 1,271,603 bytes of originals against 325,405 bytes of brotli siblings, a quarter of the traffic. The `Content-Type` still comes from the name that was asked for, the coding goes out in `Content-Encoding`, and every response carries `Vary: Accept-Encoding` so a shared cache cannot hand the compressed copy to a client that refused it. `q=0` is honoured, so is `*`, and a named coding beats the wildcard. Off by default: a directory with no siblings would gain a stat per request and nothing else.

### Fixed

- `load_dir` keys a template on its path under the directory, extension and all, so `render("dashboard")` could not find the `dashboard.html` it had just loaded. A name with no extension now also matches the `.html` or `.htm` file of that name, and a render that still finds nothing says which names are loaded instead of only the one that is not.

### Fixed

- An unterminated tag dropped everything from the opening tag to the end of the template, with no error and nothing in the page: `A{% if x %}B` rendered `A`, and `{% for n in ns %}x` rendered nothing at all, so one unclosed tag in a layout served a truncated page. An unclosed `{% if %}`, `{% for %}` or `{% block %}` is now a `ParseError` from `Template::new` naming the tag and the line it was opened on. Braces that open no tag at all, a stray `{% endif %}` among them, render as literal text instead of ending the parse.
- A `{% for %}` over a value that is not an array rendered nothing and reported nothing. It is now a `RenderError` naming the variable and what it holds.
- A nested `{% if %}` or `{% for %}` rendered the wrong page, with no error anywhere. Both took the first closing tag rather than the matching one, so an outer block ended at an inner block's `{% endif %}` and everything after it was dropped: `{% if outer %}A{% if inner %}B{% endif %}C{% endif %}D` rendered `AC` instead of `ABCD`, and a table built from two nested loops rendered `[[]` instead of `[xy][xy]`. An `{% else %}` belonging to a nested `if` was also taken for the outer one's. All three now count depth, as `{% block %}` already did.
- A tag written without spaces was not a tag. `{%if x%}` was emitted into the page as literal text and `{%endif%}` left the conditional unterminated, so the whole block vanished. Open and close tags both tolerate whitespace now.
- Dead code in `parse_if`: a loop that built a `segments` vector, commented "Actually, let us rethink this approach" and "Let me restart with a cleaner algorithm", and then threw the result away.
- The static file cache told one version of a file from another by length and mtime alone, and a filesystem only stamps mtime to its own resolution. On ext4 here that is a millisecond, and 126 of 200 consecutive same-length rewrites produced an identical stamp, so the old contents were served from memory indefinitely. A file whose mtime is less than a second old is now re-read rather than trusted.
- The static file cache had a per-file size cap and no total one, so it kept every distinct file it had ever served and never gave the memory back. An app serving user uploads through `StaticFiles` grew by the size of its upload directory: measured at 9 MB resident before and 492 MB after serving 600 files of 800 KiB once each. It is now bounded, 64 MB by default, evicting the coldest entry when the budget is reached, with `with_cache_budget` to change it. A file that is not cached is read from disk as it always was, and the per-request stat that catches a file replaced on disk is untouched.

### Changed

- Needs toxi-core 4. Nothing else changed.
- `StaticFiles::serve` takes its one revalidating `stat` with `std::fs` rather than `tokio::fs`. It is a `statx` against a dentry the last request warmed, and the trip to the blocking pool and back cost more than the syscall did. The read on a cache miss still goes to the pool. It also stopped cloning the request's `HeaderMap`, which was an allocation and a copy of every header on a path that otherwise has neither.

## 3.1.3 - 2026-12-17

- Fixed two bugs in the `{% if %}` condition parser: `find_operator` counted characters while its callers used the result as a byte offset, so a condition with a non-ASCII character before an `and`/`or` split in the wrong place or panicked; and `evaluate_comparison` used a plain substring search, so an operator inside a string literal was treated as the real one.
- Static files are served with the content types a Wasm frontend needs, `application/wasm` included.

## 3.1.2 - 2026-09-28

- **toxi-template** (`3.1.2`): renderer threads one output buffer
  through all nesting levels; static files serve small files from a
  size-capped mtime-validated memory cache with disk fallback.
  `StaticFiles::with_max_cached_file_size` tunes the cap.

## 3.1.1 - 2026-09-25

- **toxi-template** (`3.1.1`): `TemplateContext` caches the compiled engine
  after a single directory load instead of re-traversing and re-parsing on
  every render. Added `reload()` to pick up disk changes without restart.
