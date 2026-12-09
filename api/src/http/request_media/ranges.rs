use axum::http::{
    HeaderMap, HeaderValue,
    header::{IF_RANGE, RANGE},
};
use scope_service_runtime::http::ServiceError;
use std::ops::RangeInclusive;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum RequestedRange {
    Full,
    Partial(RangeInclusive<u64>),
}

pub(crate) fn requested_range(
    headers: &HeaderMap,
    size_bytes: u64,
    etag: &HeaderValue,
) -> Result<RequestedRange, ServiceError> {
    let mut values = headers.get_all(RANGE).iter();
    let Some(value) = values.next() else {
        return Ok(RequestedRange::Full);
    };
    if !if_range_matches(headers, etag) {
        return Ok(RequestedRange::Full);
    }
    if values.next().is_some() {
        return Err(ServiceError::range_not_satisfiable(size_bytes));
    }
    let value = value
        .to_str()
        .map_err(|_| ServiceError::range_not_satisfiable(size_bytes))?;
    let value = value
        .strip_prefix("bytes=")
        .filter(|value| !value.is_empty() && !value.contains(','))
        .ok_or_else(|| ServiceError::range_not_satisfiable(size_bytes))?;
    if size_bytes == 0 {
        return Err(ServiceError::range_not_satisfiable(size_bytes));
    }
    let (start, end) = value
        .split_once('-')
        .ok_or_else(|| ServiceError::range_not_satisfiable(size_bytes))?;
    let range = match (start.is_empty(), end.is_empty()) {
        (false, false) => {
            let start = parse_u64(start, size_bytes)?;
            let end = parse_u64(end, size_bytes)?;
            if start > end || start >= size_bytes {
                return Err(ServiceError::range_not_satisfiable(size_bytes));
            }
            start..=end.min(size_bytes - 1)
        }
        (false, true) => {
            let start = parse_u64(start, size_bytes)?;
            if start >= size_bytes {
                return Err(ServiceError::range_not_satisfiable(size_bytes));
            }
            start..=size_bytes - 1
        }
        (true, false) => {
            let suffix = parse_u64(end, size_bytes)?;
            if suffix == 0 {
                return Err(ServiceError::range_not_satisfiable(size_bytes));
            }
            size_bytes.saturating_sub(suffix)..=size_bytes - 1
        }
        (true, true) => return Err(ServiceError::range_not_satisfiable(size_bytes)),
    };
    Ok(RequestedRange::Partial(range))
}

fn if_range_matches(headers: &HeaderMap, etag: &HeaderValue) -> bool {
    let mut values = headers.get_all(IF_RANGE).iter();
    match (values.next(), values.next()) {
        (None, _) => true,
        (Some(value), None) => value == etag,
        (Some(_), Some(_)) => false,
    }
}

fn parse_u64(value: &str, size_bytes: u64) -> Result<u64, ServiceError> {
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ServiceError::range_not_satisfiable(size_bytes));
    }
    value
        .parse()
        .map_err(|_| ServiceError::range_not_satisfiable(size_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ETAG: HeaderValue = HeaderValue::from_static("\"abc\"");

    fn parse(value: Option<&str>, size: u64) -> Result<RequestedRange, ServiceError> {
        let mut headers = HeaderMap::new();
        if let Some(value) = value {
            headers.insert(RANGE, HeaderValue::from_str(value).unwrap());
        }
        requested_range(&headers, size, &ETAG)
    }

    #[test]
    fn parses_closed_open_and_suffix_ranges() {
        assert_eq!(parse(None, 100).unwrap(), RequestedRange::Full);
        assert_eq!(
            parse(Some("bytes=10-19"), 100).unwrap(),
            RequestedRange::Partial(10..=19)
        );
        assert_eq!(
            parse(Some("bytes=90-"), 100).unwrap(),
            RequestedRange::Partial(90..=99)
        );
        assert_eq!(
            parse(Some("bytes=-10"), 100).unwrap(),
            RequestedRange::Partial(90..=99)
        );
        assert_eq!(
            parse(Some("bytes=90-200"), 100).unwrap(),
            RequestedRange::Partial(90..=99)
        );
    }

    #[test]
    fn rejects_multiple_malformed_and_unsatisfiable_ranges() {
        for value in [
            "bytes=100-",
            "bytes=20-10",
            "bytes=-0",
            "bytes=1-2,4-5",
            "items=1-2",
            "bytes=wat",
        ] {
            assert_eq!(
                parse(Some(value), 100).unwrap_err().status(),
                axum::http::StatusCode::RANGE_NOT_SATISFIABLE
            );
        }
        assert!(parse(Some("bytes=0-0"), 0).is_err());

        let mut headers = HeaderMap::new();
        headers.append(RANGE, HeaderValue::from_static("bytes=0-1"));
        headers.append(RANGE, HeaderValue::from_static("bytes=3-4"));
        assert!(requested_range(&headers, 100, &ETAG).is_err());
    }

    #[test]
    fn range_applies_only_when_if_range_strongly_matches_the_etag() {
        let with_if_range = |if_range: &[&'static str]| {
            let mut headers = HeaderMap::new();
            headers.insert(RANGE, HeaderValue::from_static("bytes=3-6"));
            for value in if_range {
                headers.append(IF_RANGE, HeaderValue::from_static(value));
            }
            requested_range(&headers, 10, &ETAG).unwrap()
        };
        assert_eq!(with_if_range(&["\"abc\""]), RequestedRange::Partial(3..=6));
        for mismatched in [
            &["W/\"abc\""][..],
            &["\"stale\""],
            &["Wed, 21 Oct 2015 07:28:00 GMT"],
            &["\"abc\"", "\"abc\""],
        ] {
            assert_eq!(
                with_if_range(mismatched),
                RequestedRange::Full,
                "{mismatched:?}"
            );
        }
    }
}
