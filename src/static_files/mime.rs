//! The content type a file is served with.

use std::path::Path;

/// Content type table shared by the disk and cache paths.
pub(super) fn content_type_for(path: &Path) -> &'static str {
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
