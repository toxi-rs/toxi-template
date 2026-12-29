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
