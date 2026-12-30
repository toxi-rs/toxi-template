# Changelog: `toxi-template`

Per-crate history extracted from the monolith changelog
([toxi-rs/toxi-template](https://github.com/toxi-rs/toxi-template/blob/main/CHANGELOG.md)),
which remains the full documentation hub.

## Unreleased

### Fixed

- `{{ name | default }}` renders `N/A` when `name` is missing from the context, instead of failing with `VariableNotFound`. A missing name without `default` still stops the render.

## 4.0.0 - 2026-12-18

Static files with caching headers, 304 answers and byte ranges out of the box.

### Added

- `StaticFiles` sends `ETag`, `Last-Modified`, `Cache-Control` and `Accept-Ranges`, and answers `If-None-Match` and `If-Modified-Since` with 304.
- Byte ranges for static files, including open and suffix ranges, `If-Range`, and 416 for a range outside the file.
- `StaticFiles::with_cache_control`, for long-lived hashed assets.
- `StaticFiles::with_precompressed`, which sends a `.br` or `.gz` file next to an asset when the client accepts it.
- `StaticFiles::with_cache_budget`. The static file memory cache is capped at 64 MB by default.

### Fixed

- `render("dashboard")` finds `dashboard.html` loaded by `load_dir`, and a missing template error lists the loaded names.
- An unclosed `{% if %}`, `{% for %}` or `{% block %}` is a `ParseError` naming the tag and line, instead of truncating the page.
- A `{% for %}` over a value that is not an array is a `RenderError`.
- Nested `{% if %}` and `{% for %}` blocks, and a nested `{% else %}`, render correctly.
- Tags written without spaces, such as `{%if x%}`, work.
- A static file rewritten within the same filesystem timestamp is no longer served stale from memory.

### Changed

- **Breaking:** a template with an unclosed `{% if %}`, `{% for %}` or `{% block %}` now fails to parse. 3.x rendered it with everything after the tag silently dropped; close the tag.
- Static files answer a `Range` request with 206 and the requested bytes, and a matching conditional request with 304 and no body, where 3.x sent 200 and the whole file.
- `static_handler` returns a handler that is `Clone`, so it can be registered on a route.
- Needs toxi-core 4.
- The minimum supported Rust version is now 1.89.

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
