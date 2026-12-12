use super::*;
use serde::de::DeserializeOwned;
use std::{future::IntoFuture, pin::Pin};

pub(super) trait Bearer<'a> {
    fn bearer(self) -> Option<&'a str>;
}

impl<'a> Bearer<'a> for &'a str {
    fn bearer(self) -> Option<&'a str> {
        Some(self)
    }
}

impl<'a> Bearer<'a> for &'a String {
    fn bearer(self) -> Option<&'a str> {
        Some(self)
    }
}

impl<'a> Bearer<'a> for Option<&'a str> {
    fn bearer(self) -> Option<&'a str> {
        self
    }
}

pub(super) trait JsonBody {
    fn into_json(self) -> Option<String>;
}

impl JsonBody for &str {
    fn into_json(self) -> Option<String> {
        Some(self.to_string())
    }
}

impl JsonBody for String {
    fn into_json(self) -> Option<String> {
        Some(self)
    }
}

impl JsonBody for &String {
    fn into_json(self) -> Option<String> {
        Some(self.clone())
    }
}

impl JsonBody for serde_json::Value {
    fn into_json(self) -> Option<String> {
        Some(self.to_string())
    }
}

impl JsonBody for &serde_json::Value {
    fn into_json(self) -> Option<String> {
        Some(self.to_string())
    }
}

impl JsonBody for Option<&str> {
    fn into_json(self) -> Option<String> {
        self.map(str::to_string)
    }
}

pub(super) trait TestClient {
    fn app(&self) -> axum::Router;

    fn request<'a>(
        &self,
        method: &str,
        uri: impl AsRef<str>,
        bearer: impl Bearer<'a>,
        body: impl JsonBody,
    ) -> Call {
        let uri = uri.as_ref();
        let mut request = Request::builder().method(method).uri(uri).header(
            scope_api_contract::CLI_PROTOCOL_HEADER,
            scope_api_contract::CLI_PROTOCOL_VERSION,
        );
        if let Some(bearer) = bearer.bearer() {
            request = request.header(AUTHORIZATION, bearer);
        }
        let body = body.into_json();
        if body.is_some() {
            request = request.header(CONTENT_TYPE, "application/json");
        }
        Call {
            app: self.app(),
            label: format!("{method} {uri}"),
            request,
            body: body.map(Body::from).unwrap_or_else(Body::empty),
        }
    }

    fn get<'a>(&self, uri: impl AsRef<str>, bearer: impl Bearer<'a>) -> Call {
        self.request("GET", uri, bearer, None)
    }

    fn delete<'a>(&self, uri: impl AsRef<str>, bearer: impl Bearer<'a>) -> Call {
        self.request("DELETE", uri, bearer, None)
    }

    fn post<'a>(&self, uri: impl AsRef<str>, bearer: impl Bearer<'a>, body: impl JsonBody) -> Call {
        self.request("POST", uri, bearer, body)
    }

    fn put<'a>(&self, uri: impl AsRef<str>, bearer: impl Bearer<'a>, body: impl JsonBody) -> Call {
        self.request("PUT", uri, bearer, body)
    }

    fn patch<'a>(
        &self,
        uri: impl AsRef<str>,
        bearer: impl Bearer<'a>,
        body: impl JsonBody,
    ) -> Call {
        self.request("PATCH", uri, bearer, body)
    }
}

impl TestClient for axum::Router {
    fn app(&self) -> axum::Router {
        self.clone()
    }
}

impl TestClient for AppState {
    fn app(&self) -> axum::Router {
        router(self.clone())
    }
}

#[must_use]
pub(super) struct Call {
    app: axum::Router,
    label: String,
    request: axum::http::request::Builder,
    body: Body,
}

impl Call {
    pub(super) fn header(mut self, name: impl AsRef<str>, value: impl AsRef<str>) -> Self {
        self.request = self.request.header(name.as_ref(), value.as_ref());
        self
    }

    pub(super) async fn send(self) -> Response {
        let request = self.request.body(self.body).unwrap();
        self.app.oneshot(request).await.unwrap()
    }

    pub(super) async fn status(self) -> StatusCode {
        self.send().await.status()
    }

    pub(super) async fn expect_status(self, expected: StatusCode) -> Response {
        let label = self.label.clone();
        let response = self.send().await;
        assert_eq!(response.status(), expected, "{label}");
        response
    }

    pub(super) async fn bytes(self) -> (StatusCode, Vec<u8>) {
        self.bytes_with_limit(1024 * 1024).await
    }

    pub(super) async fn bytes_with_limit(self, limit: usize) -> (StatusCode, Vec<u8>) {
        let response = self.send().await;
        let status = response.status();
        let body = to_bytes(response.into_body(), limit).await.unwrap();
        (status, body.to_vec())
    }

    pub(super) async fn json(self) -> serde_json::Value {
        response_json(self.send().await).await
    }

    pub(super) async fn expect(self, expected: StatusCode) -> serde_json::Value {
        self.expect_as(expected).await
    }

    pub(super) async fn ok(self) -> serde_json::Value {
        self.expect(StatusCode::OK).await
    }

    pub(super) async fn expect_as<T: DeserializeOwned>(self, expected: StatusCode) -> T {
        let label = self.label.clone();
        let (status, body) = self.bytes().await;
        assert_eq!(
            status,
            expected,
            "{label}; body: {}",
            String::from_utf8_lossy(&body)
        );
        serde_json::from_slice(&body).unwrap()
    }

    pub(super) async fn ok_as<T: DeserializeOwned>(self) -> T {
        self.expect_as(StatusCode::OK).await
    }
}

impl IntoFuture for Call {
    type Output = Response;
    type IntoFuture = Pin<Box<dyn Future<Output = Response> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.send())
    }
}
