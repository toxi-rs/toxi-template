//! Bytes on disk or in the cache, turned into a response.

use super::*;

impl StaticFiles {
    /// Turn file bytes into a response, honouring whatever the request
    /// already knows: a validator that still matches is answered 304 with
    /// no body at all, and a range is answered 206 with the slice.
    pub(super) fn respond(
        &self,
        content: bytes::Bytes,
        content_type: &'static str,
        validators: Validators,
        request: &http::HeaderMap,
        encoding: Option<&'static str>,
    ) -> Result<ToxiResponse> {
        use hyper::{Response, header};
        use http::StatusCode;

        // Which representation went out is part of what a shared cache has
        // to key on, so it is said on the 304 as well as the 200.
        let vary = |headers: &mut http::HeaderMap| {
            if self.precompressed {
                headers.insert(
                    header::VARY,
                    http::HeaderValue::from_static("Accept-Encoding"),
                );
            }
            if let Some(coding) = encoding {
                headers.insert(
                    header::CONTENT_ENCODING,
                    http::HeaderValue::from_static(coding),
                );
            }
        };

        if caching::is_unchanged(request, &validators) {
            let mut res = Response::builder()
                .status(StatusCode::NOT_MODIFIED)
                .header(header::SERVER, SERVER_HEADER)
                .body(toxi_core::types::Body::empty())
                .map_err(build_failed)?;
            validators.apply(res.headers_mut(), &self.cache_control);
            vary(res.headers_mut());
            return Ok(ToxiResponse::new(res));
        }

        let total = validators.len;
        let wanted = if caching::range_is_current(request, &validators) {
            caching::parse_range(request, total)
        } else {
            Requested::Whole
        };

        let (status, body, content_range) = match wanted {
            Requested::Whole => (StatusCode::OK, content, None),
            Requested::Unsatisfiable => {
                let (status, range) = caching::unsatisfiable_range(total);
                (status, bytes::Bytes::new(), Some(range))
            }
            Requested::Slice { start, end } => {
                // The slice shares the buffer; no copy.
                let slice = content.slice(start as usize..=end as usize);
                (
                    StatusCode::PARTIAL_CONTENT,
                    slice,
                    Some(caching::content_range(start, end, total)),
                )
            }
        };

        let mut res = Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, content_type)
            .header(header::CONTENT_LENGTH, body.len())
            .header(header::SERVER, SERVER_HEADER)
            .body(toxi_core::types::Body::from(body))
            .map_err(build_failed)?;
        validators.apply(res.headers_mut(), &self.cache_control);
        vary(res.headers_mut());
        if let Some(range) = content_range {
            res.headers_mut().insert(header::CONTENT_RANGE, range);
        }

        Ok(ToxiResponse::new(res))
    }

    /// The precompressed sibling to send instead of the file itself.
    ///
    /// Existence decides it, the way every other server that does this
    /// decides it: a build step that writes a `.br` larger than its source
    /// has a bug of its own, and stat-ing both to find out costs the request
    /// a syscall on every hit.
    pub(super) fn variant(
        &self,
        path: &Path,
        request: &http::HeaderMap,
    ) -> Option<(PathBuf, std::fs::Metadata, &'static str)> {
        if !self.precompressed {
            return None;
        }
        let accept = request.get(http::header::ACCEPT_ENCODING)?.to_str().ok()?;
        for (coding, suffix) in [("br", ".br"), ("gzip", ".gz")] {
            if !accepts(accept, coding) {
                continue;
            }
            let mut name = path.as_os_str().to_os_string();
            name.push(suffix);
            let candidate = PathBuf::from(name);
            match std::fs::metadata(&candidate) {
                Ok(meta) if meta.is_file() => return Some((candidate, meta, coding)),
                _ => {}
            }
        }
        None
    }
}

/// Whether an `Accept-Encoding` header takes this coding.
///
/// Enough of RFC 9110 to be right about the headers browsers send: the name
/// or `*`, and `q=0` means no however it is spelled.
pub(super) fn accepts(header: &str, coding: &str) -> bool {
    let mut wildcard = None;
    for part in header.split(',') {
        let mut fields = part.split(';');
        let Some(name) = fields.next().map(str::trim) else {
            continue;
        };
        let wanted = !fields.any(|param| {
            let param = param.trim();
            param
                .strip_prefix("q=")
                .is_some_and(|q| q.parse::<f32>().is_ok_and(|q| q <= 0.0))
        });
        if name.eq_ignore_ascii_case(coding) {
            return wanted;
        }
        if name == "*" {
            wildcard = Some(wanted);
        }
    }
    wildcard.unwrap_or(false)
}

fn build_failed(e: http::Error) -> Error {
    Error::InternalServerError(format!("Failed to build response: {e}"))
}
