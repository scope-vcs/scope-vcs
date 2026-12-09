use http_body::{Body as HttpBody, Frame, SizeHint};
use opentelemetry::global;
use opentelemetry_http::HeaderInjector;
use reqwest::{Body, RequestBuilder, Response, ResponseBuilderExt as _};
use std::{
    pin::Pin,
    task::{Context, Poll},
};
use tracing::Instrument as _;
use tracing_opentelemetry::OpenTelemetrySpanExt as _;

pub async fn send_traced(
    request: RequestBuilder,
    route: &'static str,
) -> reqwest::Result<Response> {
    let (client, request) = request.build_split();
    let mut request = request.map_err(reqwest::Error::without_url)?;
    let span = tracing::info_span!(
        target: "scope_service_runtime",
        "HTTP request",
        otel.kind = "client",
        otel.status_code = tracing::field::Empty,
        http.request.method = %request.method(),
        server.address = request.url().host_str().unwrap_or("unknown"),
        http.route = route,
        http.response.status_code = tracing::field::Empty,
    );
    global::get_text_map_propagator(|propagator| {
        propagator.inject_context(&span.context(), &mut HeaderInjector(request.headers_mut()));
    });
    let response = match client.execute(request).instrument(span.clone()).await {
        Ok(response) => response,
        Err(error) => {
            span.record("otel.status_code", "ERROR");
            return Err(error.without_url());
        }
    };
    span.record("http.response.status_code", response.status().as_u16());
    if response.status().is_server_error() {
        span.record("otel.status_code", "ERROR");
    }
    Ok(with_span_until_body_ends(response, span))
}

fn with_span_until_body_ends(response: Response, span: tracing::Span) -> Response {
    let url = response.url().clone();
    let (mut parts, body) = http::Response::<Body>::from(response).into_parts();
    #[expect(clippy::expect_used)]
    let (url_parts, ()) = http::Response::builder()
        .url(url)
        .body(())
        .expect("an empty response with a URL is valid")
        .into_parts();
    parts.extensions.extend(url_parts.extensions);
    Response::from(http::Response::from_parts(
        parts,
        Body::wrap(SpannedBody { inner: body, span }),
    ))
}

struct SpannedBody {
    inner: Body,
    span: tracing::Span,
}

impl HttpBody for SpannedBody {
    type Data = bytes::Bytes;
    type Error = reqwest::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let span = self.span.clone();
        let _entered = span.enter();
        let frame = Pin::new(&mut self.inner).poll_frame(context);
        if let Poll::Ready(Some(Err(_))) = &frame {
            span.record("otel.status_code", "ERROR");
        }
        frame
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn failed_requests_do_not_expose_signed_urls() {
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = closed.local_addr().unwrap();
        drop(closed);
        let error = send_traced(
            reqwest::Client::new().head(format!("http://{address}/object?X-Amz-Signature=secret")),
            "/{object_key}",
        )
        .await
        .unwrap_err();
        assert!(error.is_connect(), "{error}");
        assert!(!error.to_string().contains("X-Amz-Signature"), "{error}");
    }
}
