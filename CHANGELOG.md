# Changelog: `toxi-template`

Per-crate history extracted from the monolith changelog
([toxi-rs/toxi-template](https://github.com/toxi-rs/toxi-template/blob/main/CHANGELOG.md)),
which remains the full documentation hub.

## 4.0.0 - 2026-12-18

### Fixed

- The static file cache told one version of a file from another by length and mtime alone, and a filesystem only stamps mtime to its own resolution. On ext4 here that is a millisecond, and 126 of 200 consecutive same-length rewrites produced an identical stamp, so the old contents were served from memory indefinitely. A file whose mtime is less than a second old is now re-read rather than trusted.
- The static file cache had a per-file size cap and no total one, so it kept every distinct file it had ever served and never gave the memory back. An app serving user uploads through `StaticFiles` grew by the size of its upload directory: measured at 9 MB resident before and 492 MB after serving 600 files of 800 KiB once each. It is now bounded, 64 MB by default, evicting the coldest entry when the budget is reached, with `with_cache_budget` to change it. A file that is not cached is read from disk as it always was, and the per-request stat that catches a file replaced on disk is untouched.

### Changed

- Needs toxi-core 4. Nothing else changed.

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
