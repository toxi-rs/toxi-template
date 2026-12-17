# Changelog — `toxi-template`

Per-crate history extracted from the monolith changelog
([meshackbahati/toxi](https://github.com/meshackbahati/toxi/blob/main/CHANGELOG.md)),
which remains the full documentation hub.

## 3.2.0 - 2026-12-17

- Fixed two bugs in the `{% if %}` condition parser: `find_operator` counted characters while its callers used the result as a byte offset, so a condition with a non-ASCII character before an `and`/`or` split in the wrong place or panicked; and `evaluate_comparison` used a plain substring search, so an operator inside a string literal was treated as the real one.
- Static files are served with the content types a Wasm frontend needs, `application/wasm` included.

## [3.1.2] - 2026-09-28

- **toxi-template** (`3.1.2`): renderer threads one output buffer
  through all nesting levels; static files serve small files from a
  size-capped mtime-validated memory cache with disk fallback.
  `StaticFiles::with_max_cached_file_size` tunes the cap.

## Unreleased

- **toxi-template** (`3.1.1`): loop rendering reuses one context instead
  of cloning the full context map per element.

## 3.1.5

- **toxi-template** (`3.1.1`): `TemplateContext` caches the compiled engine
  after a single directory load instead of re-traversing and re-parsing on
  every render. Added `reload()` to pick up disk changes without restart.
