use crate::{state::AppState, vcs::StoredJson};
use axum::{
    body::{Body, Bytes, HttpBody as _},
    extract::{Request, State},
    http::{
        HeaderMap, HeaderValue, Method, StatusCode,
        header::{
            ACCEPT_ENCODING, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_TYPE, ETAG, IF_NONE_MATCH,
            VARY,
        },
    },
    middleware::Next,
    response::{IntoResponse, Response},
};
use scope_api_contract::routes;
use sha2::{Digest, Sha256};
use tower_http::compression::{
    CompressionLayer, CompressionLevel,
    predicate::{Predicate, SizeAbove},
};

pub(crate) const COMPRESSION_MIN_BYTES: u16 = 1024;
const MAX_TAGGED_BODY_BYTES: u64 = 16 * 1024 * 1024;
const DEFAULT_CACHE_CONTROL: HeaderValue = HeaderValue::from_static("private, no-cache");

pub(crate) fn compression_layer() -> CompressionLayer<impl Predicate> {
    CompressionLayer::new()
        .no_deflate()
        .quality(CompressionLevel::Precise(4))
        .compress_when(SizeAbove::new(COMPRESSION_MIN_BYTES).and(compressible_content_type))
}

fn compressible_content_type(
    _: StatusCode,
    _: axum::http::Version,
    headers: &HeaderMap,
    _: &axum::http::Extensions,
) -> bool {
    let Some(mime) = media_type(headers) else {
        return false;
    };
    match mime.split_once('/') {
        Some(("text", subtype)) => subtype != "event-stream",
        Some(("application", subtype)) => {
            matches!(subtype, "json" | "javascript" | "xml") || subtype.ends_with("+json")
        }
        Some(("image", "svg+xml")) => true,
        _ => false,
    }
}

fn media_type(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(CONTENT_TYPE)?.to_str().ok()?;
    let mime = value.split(';').next()?.trim();
    Some(mime.to_ascii_lowercase())
}

pub(crate) async fn etag_json_reads(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if request.method() != Method::GET || path == routes::HEALTH || path == routes::READINESS {
        return next.run(request).await;
    }
    let conditions = if_none_match_headers(request.headers());
    let response = next.run(request).await;
    if !is_taggable(&response) {
        return response;
    }

    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, MAX_TAGGED_BODY_BYTES as usize).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let stored = parts.extensions.get::<StoredJson>();
    let Some(etag) = stored.map_or_else(|| weak_etag(&bytes), |reply| reply.etag.clone()) else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    parts.headers.insert(ETAG, etag.clone());
    parts
        .headers
        .entry(CACHE_CONTROL)
        .or_insert(DEFAULT_CACHE_CONTROL);

    if if_none_match_matches(&conditions, &etag) {
        let mut not_modified = StatusCode::NOT_MODIFIED.into_response();
        let headers = not_modified.headers_mut();
        for name in [ETAG, CACHE_CONTROL, VARY] {
            for value in parts.headers.get_all(&name) {
                headers.append(name.clone(), value.clone());
            }
        }
        if bytes.len() >= usize::from(COMPRESSION_MIN_BYTES) && !varies_on_encoding(headers) {
            headers.append(VARY, HeaderValue::from_static("accept-encoding"));
        }
        return not_modified;
    }
    Response::from_parts(parts, Body::from(bytes))
}

pub(crate) async fn reuse_compressed_replies(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let mut response = next.run(request).await;
    let Some(encoding) = response.headers().get(CONTENT_ENCODING).cloned() else {
        return response;
    };
    let Some(reply) = response.extensions_mut().remove::<StoredJson>() else {
        return response;
    };
    let (parts, body) = response.into_parts();
    match state.view_files.encoded(reply, encoding, body).await {
        Ok(bytes) => Response::from_parts(parts, Body::from(bytes)),
        Err(error) => error.into_response(),
    }
}

fn is_taggable(response: &Response) -> bool {
    response.status() == StatusCode::OK
        && !response.headers().contains_key(ETAG)
        && media_type(response.headers()).is_some_and(|mime| mime == "application/json")
        && response
            .body()
            .size_hint()
            .exact()
            .is_some_and(|bytes| bytes <= MAX_TAGGED_BODY_BYTES)
}

pub(crate) fn weak_etag(body: &Bytes) -> Option<HeaderValue> {
    let digest = Sha256::digest(body);
    HeaderValue::try_from(format!("W/\"{}\"", hex::encode(&digest[..16]))).ok()
}

fn varies_on_encoding(headers: &HeaderMap) -> bool {
    headers
        .get_all(VARY)
        .iter()
        .flat_map(|value| list_elements(value.as_bytes()))
        .any(|name| name == b"*" || name.eq_ignore_ascii_case(ACCEPT_ENCODING.as_str().as_bytes()))
}

fn if_none_match_headers(request_headers: &HeaderMap) -> HeaderMap {
    let mut conditions = HeaderMap::new();
    for value in request_headers.get_all(IF_NONE_MATCH) {
        conditions.append(IF_NONE_MATCH, value.clone());
    }
    conditions
}

pub(crate) fn if_none_match_matches(request_headers: &HeaderMap, etag: &HeaderValue) -> bool {
    let tags = request_headers
        .get_all(IF_NONE_MATCH)
        .iter()
        .flat_map(|value| list_elements(value.as_bytes()))
        .collect::<Vec<_>>();
    if tags == [b"*".as_slice()] {
        return true;
    }
    let etag = opaque_tag(etag.as_bytes());
    !tags.contains(&b"*".as_slice()) && tags.iter().any(|tag| opaque_tag(tag) == etag)
}

fn opaque_tag(tag: &[u8]) -> &[u8] {
    tag.strip_prefix(b"W/").unwrap_or(tag)
}

fn list_elements(value: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut quoted = false;
    value
        .split(move |&byte| {
            quoted ^= byte == b'"';
            byte == b',' && !quoted
        })
        .map(<[u8]>::trim_ascii)
        .filter(|element| !element.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conditions(values: &[&'static str]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append(IF_NONE_MATCH, HeaderValue::from_static(value));
        }
        headers
    }

    #[test]
    fn if_none_match_uses_weak_comparison_lists_and_star() {
        let weak = HeaderValue::from_static("W/\"abc\"");
        let strong = HeaderValue::from_static("\"abc\"");
        for etag in [&weak, &strong] {
            for matching in [
                &["W/\"abc\""][..],
                &["\"abc\""],
                &["\"x\", W/\"abc\""],
                &["\"x\"", "\"abc\""],
                &["*"],
                &["\"a,b\", \"abc\""],
            ] {
                assert!(
                    if_none_match_matches(&conditions(matching), etag),
                    "{matching:?}"
                );
            }
            for missing in [&[][..], &["\"abd\""], &["W/\"ab\""], &["*, \"abc\""]] {
                assert!(
                    !if_none_match_matches(&conditions(missing), etag),
                    "{missing:?}"
                );
            }
        }
    }

    #[test]
    fn compression_is_limited_to_text_like_types() {
        let compressible = |content_type: &'static str| {
            let mut headers = HeaderMap::new();
            headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
            compressible_content_type(
                StatusCode::OK,
                axum::http::Version::HTTP_11,
                &headers,
                &axum::http::Extensions::new(),
            )
        };
        for yes in [
            "application/json",
            "application/json; charset=utf-8",
            "Application/JSON",
            "application/problem+json",
            "text/plain; charset=utf-8",
            "text/html",
            "image/svg+xml",
        ] {
            assert!(compressible(yes), "{yes}");
        }
        for no in [
            "text/event-stream",
            "application/octet-stream",
            "application/x-git-upload-pack-result",
            "image/png",
            "video/mp4",
            "audio/ogg",
            "application/grpc",
        ] {
            assert!(!compressible(no), "{no}");
        }
    }

    #[test]
    fn weak_etag_is_a_128_bit_body_digest() {
        let etag = weak_etag(&Bytes::from_static(b"{}")).unwrap();
        let text = etag.to_str().unwrap();
        assert_eq!(text.len(), "W/\"\"".len() + 32);
        assert!(text.starts_with("W/\"") && text.ends_with('"'));
        assert_ne!(Some(etag), weak_etag(&Bytes::from_static(b"{ }")));
    }
}
