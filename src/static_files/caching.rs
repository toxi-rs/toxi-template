//! Validators, conditional requests and byte ranges.
//!
//! What this buys an application is the request that never carries a body:
//! a browser revalidates with an ETag and gets 304, and a media player asks
//! for the slice it wants instead of the whole file.

use std::time::SystemTime;

use http::{header, HeaderMap, HeaderValue, StatusCode};

/// Cache-Control for assets whose URL does not change with their contents.
///
/// Revalidation is cheap once there is an ETag: the request still happens,
/// the body does not. An application serving fingerprinted filenames should
/// say so with [`super::StaticFiles::with_cache_control`] and get a far
/// longer life out of them.
pub const DEFAULT_CACHE_CONTROL: &str = "public, max-age=0, must-revalidate";

/// A file's identity, as the headers see it.
#[derive(Clone, Copy)]
pub struct Validators {
    pub len: u64,
    pub modified: Option<SystemTime>,
}

impl Validators {
    /// A strong ETag over length and mtime, the same evidence the in-memory
    /// cache uses to tell one version of a file from another.
    pub fn etag(&self) -> String {
        let stamp = self
            .modified
            .and_then(|m| m.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map(|d| (d.as_secs(), d.subsec_nanos()))
            .unwrap_or((0, 0));
        format!("\"{:x}-{:x}.{:x}\"", self.len, stamp.0, stamp.1)
    }

    /// Write `ETag`, `Last-Modified`, `Cache-Control` and `Accept-Ranges`.
    pub fn apply(&self, headers: &mut HeaderMap, cache_control: &str) {
        if let Ok(value) = HeaderValue::from_str(&self.etag()) {
            headers.insert(header::ETAG, value);
        }
        if let Some(modified) = self.modified {
            if let Ok(value) = HeaderValue::from_str(&httpdate::fmt_http_date(modified)) {
                headers.insert(header::LAST_MODIFIED, value);
            }
        }
        if let Ok(value) = HeaderValue::from_str(cache_control) {
            headers.insert(header::CACHE_CONTROL, value);
        }
        headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    }
}

/// Whether the client already holds this version.
///
/// RFC 9110 gives `If-None-Match` precedence: a client that sent both is
/// answered on the ETag alone, because a date has one-second resolution and
/// an ETag does not.
pub fn is_unchanged(request: &HeaderMap, validators: &Validators) -> bool {
    if let Some(value) = request.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) {
        return etag_matches(value, &validators.etag());
    }

    let Some(since) = request
        .get(header::IF_MODIFIED_SINCE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| httpdate::parse_http_date(v).ok())
    else {
        return false;
    };
    let Some(modified) = validators.modified else {
        return false;
    };
    // Both sides are truncated to the second: HTTP dates carry nothing
    // finer, and a file written 400ms after the header was sent would
    // otherwise read as unchanged.
    secs(modified) <= secs(since)
}

fn secs(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Whether an `If-None-Match` list covers this entity.
///
/// `*` matches anything that exists. Otherwise each candidate is compared
/// weakly, which is what a GET calls for: `W/"x"` and `"x"` are the same
/// representation as far as a cache revalidation is concerned.
fn etag_matches(header_value: &str, etag: &str) -> bool {
    let header_value = header_value.trim();
    if header_value == "*" {
        return true;
    }
    header_value
        .split(',')
        .map(|candidate| candidate.trim().trim_start_matches("W/").trim())
        .any(|candidate| candidate == etag)
}

/// Whether `If-Range` still names this version, so the range may be served.
///
/// An absent header means yes. A mismatch means the client is holding a
/// different version and has to be given the whole thing.
pub fn range_is_current(request: &HeaderMap, validators: &Validators) -> bool {
    let Some(value) = request.get(header::IF_RANGE).and_then(|v| v.to_str().ok()) else {
        return true;
    };
    let value = value.trim();
    if value.starts_with('"') || value.starts_with("W/") {
        return etag_matches(value, &validators.etag());
    }
    match (httpdate::parse_http_date(value).ok(), validators.modified) {
        (Some(asked), Some(modified)) => secs(modified) == secs(asked),
        _ => false,
    }
}

/// What a `Range` header asked for.
#[derive(Debug, PartialEq, Eq)]
pub enum Requested {
    /// No usable range header. Serve the whole thing.
    Whole,
    /// Byte offsets, both inclusive, already clamped to the file.
    Slice { start: u64, end: u64 },
    /// A range header that named nothing inside the file. 416.
    Unsatisfiable,
}

/// Parse a `Range` header against a known length.
///
/// Only `bytes` is understood, and only a single range: a request for
/// several is answered with the whole representation, which RFC 9110
/// allows and which costs less than a multipart body. Anything malformed
/// is ignored rather than refused, so a broken proxy cannot turn a working
/// asset into an error.
pub fn parse_range(request: &HeaderMap, len: u64) -> Requested {
    let Some(value) = request.get(header::RANGE).and_then(|v| v.to_str().ok()) else {
        return Requested::Whole;
    };
    let Some(spec) = value.trim().strip_prefix("bytes=") else {
        return Requested::Whole;
    };
    let mut parts = spec.split(',');
    let Some(first) = parts.next().map(str::trim) else {
        return Requested::Whole;
    };
    if parts.next().is_some() {
        return Requested::Whole;
    }

    let Some((from, to)) = first.split_once('-') else {
        return Requested::Whole;
    };
    let (from, to) = (from.trim(), to.trim());

    let (start, end) = if from.is_empty() {
        // A suffix range: the last N bytes.
        let Ok(suffix) = to.parse::<u64>() else {
            return Requested::Whole;
        };
        if suffix == 0 || len == 0 {
            return Requested::Unsatisfiable;
        }
        (len.saturating_sub(suffix), len - 1)
    } else {
        let Ok(start) = from.parse::<u64>() else {
            return Requested::Whole;
        };
        if start >= len {
            return Requested::Unsatisfiable;
        }
        let end = if to.is_empty() {
            len - 1
        } else {
            match to.parse::<u64>() {
                // A last-byte past the end is clamped, not refused.
                Ok(end) => end.min(len - 1),
                Err(_) => return Requested::Whole,
            }
        };
        if end < start {
            return Requested::Unsatisfiable;
        }
        (start, end)
    };

    Requested::Slice { start, end }
}

/// `Content-Range` for a slice that was served.
pub fn content_range(start: u64, end: u64, len: u64) -> HeaderValue {
    HeaderValue::from_str(&format!("bytes {start}-{end}/{len}"))
        .unwrap_or_else(|_| HeaderValue::from_static("bytes */0"))
}

/// `Content-Range` for a range that named nothing inside the file.
pub fn unsatisfiable_range(len: u64) -> (StatusCode, HeaderValue) {
    (
        StatusCode::RANGE_NOT_SATISFIABLE,
        HeaderValue::from_str(&format!("bytes */{len}"))
            .unwrap_or_else(|_| HeaderValue::from_static("bytes */0")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(
                http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        map
    }

    fn validators() -> Validators {
        Validators {
            len: 100,
            modified: Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000)),
        }
    }

    #[test]
    fn a_plain_range_is_a_slice() {
        assert_eq!(
            parse_range(&headers(&[("range", "bytes=0-49")]), 100),
            Requested::Slice { start: 0, end: 49 }
        );
    }

    #[test]
    fn an_open_ended_range_runs_to_the_end() {
        assert_eq!(
            parse_range(&headers(&[("range", "bytes=50-")]), 100),
            Requested::Slice { start: 50, end: 99 }
        );
    }

    #[test]
    fn a_suffix_range_counts_back_from_the_end() {
        assert_eq!(
            parse_range(&headers(&[("range", "bytes=-20")]), 100),
            Requested::Slice { start: 80, end: 99 }
        );
        // Longer than the file: the whole file, not an error.
        assert_eq!(
            parse_range(&headers(&[("range", "bytes=-500")]), 100),
            Requested::Slice { start: 0, end: 99 }
        );
    }

    #[test]
    fn a_last_byte_past_the_end_is_clamped() {
        assert_eq!(
            parse_range(&headers(&[("range", "bytes=90-100000")]), 100),
            Requested::Slice { start: 90, end: 99 }
        );
    }

    #[test]
    fn a_range_outside_the_file_is_unsatisfiable() {
        assert_eq!(
            parse_range(&headers(&[("range", "bytes=200-300")]), 100),
            Requested::Unsatisfiable
        );
        assert_eq!(
            parse_range(&headers(&[("range", "bytes=60-50")]), 100),
            Requested::Unsatisfiable
        );
        assert_eq!(
            parse_range(&headers(&[("range", "bytes=-0")]), 100),
            Requested::Unsatisfiable
        );
    }

    /// Nonsense must not turn a working asset into an error page.
    #[test]
    fn junk_falls_back_to_the_whole_file() {
        for junk in [
            "bytes=abc-def",
            "items=0-10",
            "bytes=",
            "bytes=0-1,5-6",
            "0-10",
            "bytes=--5",
            "bytes=9999999999999999999999-",
        ] {
            assert_eq!(
                parse_range(&headers(&[("range", junk)]), 100),
                Requested::Whole,
                "{junk} was not ignored"
            );
        }
    }

    #[test]
    fn an_etag_match_is_unchanged() {
        let v = validators();
        let tag = v.etag();
        assert!(is_unchanged(&headers(&[("if-none-match", &tag)]), &v));
        assert!(is_unchanged(
            &headers(&[("if-none-match", &format!("W/{tag}"))]),
            &v
        ));
        assert!(is_unchanged(&headers(&[("if-none-match", "*")]), &v));
        assert!(is_unchanged(
            &headers(&[("if-none-match", &format!("\"other\", {tag}"))]),
            &v
        ));
        assert!(!is_unchanged(&headers(&[("if-none-match", "\"other\"")]), &v));
    }

    /// An ETag beats a date when both are sent, because a second of
    /// resolution is not enough to tell two versions apart.
    #[test]
    fn an_etag_wins_over_a_date() {
        let v = validators();
        let ancient = httpdate::fmt_http_date(SystemTime::UNIX_EPOCH);
        assert!(!is_unchanged(
            &headers(&[("if-none-match", "\"stale\""), ("if-modified-since", &ancient)]),
            &v
        ));
    }

    #[test]
    fn a_date_at_or_after_the_mtime_is_unchanged() {
        let v = validators();
        let same = httpdate::fmt_http_date(v.modified.unwrap());
        assert!(is_unchanged(&headers(&[("if-modified-since", &same)]), &v));
        let before = httpdate::fmt_http_date(
            v.modified.unwrap() - std::time::Duration::from_secs(10),
        );
        assert!(!is_unchanged(&headers(&[("if-modified-since", &before)]), &v));
    }

    #[test]
    fn if_range_guards_the_slice() {
        let v = validators();
        assert!(range_is_current(&HeaderMap::new(), &v));
        assert!(range_is_current(&headers(&[("if-range", &v.etag())]), &v));
        assert!(!range_is_current(&headers(&[("if-range", "\"gone\"")]), &v));
    }

    #[test]
    fn an_etag_changes_with_the_file() {
        let a = validators();
        let mut b = a;
        b.len = 101;
        assert_ne!(a.etag(), b.etag());
        let mut c = a;
        c.modified = Some(a.modified.unwrap() + std::time::Duration::from_secs(1));
        assert_ne!(a.etag(), c.etag());
    }
}
