use crate::{auth::StoredCliSession, error::CliError};
use anyhow::Context;
use reqwest::{
    StatusCode,
    blocking::{Client, ClientBuilder, RequestBuilder, Response},
    header::{HeaderMap, HeaderValue},
};
pub(crate) use scope_api_contract::routes::{
    cli_browser_login_exchange as cli_browser_login_exchange_path,
    cli_device_login_poll as cli_device_login_poll_path,
};
pub(crate) use scope_api_contract::*;
pub use scope_api_contract::{ErrorCode, ErrorResponse};
use scope_domain::repo_config::RepoConfig as DomainRepoConfig;
use serde::de::DeserializeOwned;
use std::{io::Read as _, time::Duration};

mod early;
mod history;
mod request_attachments;
mod requests;
mod visibility;
pub use early::EarlyReads;
pub(crate) use history::*;
pub(crate) use request_attachments::*;
pub(crate) use requests::*;
pub(crate) use visibility::VisibilityClient;

pub(crate) const DEFAULT_API_URL: &str = "https://api.scopevcs.com";
pub(crate) const MAX_RESPONSE_BYTES: u64 = 1 << 30;

pub struct AuthenticatedSession {
    pub(crate) credentials: StoredCliSession,
    pub(crate) user: UserResponse,
    pub(crate) early: EarlyReads,
}

impl AuthenticatedSession {
    pub fn api(&self) -> ApiSession<'_> {
        ApiSession {
            early: Some(&self.early),
            ..self.credentials.api()
        }
    }

    #[must_use]
    pub fn answering(self, early: EarlyReads) -> Self {
        Self { early, ..self }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Bearer<'a> {
    Stored(&'a StoredCliSession),
    Issued(&'a str),
}

impl Bearer<'_> {
    pub(crate) fn current(self) -> anyhow::Result<String> {
        match self {
            Bearer::Stored(session) => session.current_token(),
            Bearer::Issued(token) => Ok(token.to_string()),
        }
    }
}

#[derive(Clone, Copy)]
pub struct ApiSession<'a> {
    pub(crate) client: &'a Client,
    pub(crate) base_url: &'a str,
    pub(crate) bearer: Bearer<'a>,
    early: Option<&'a EarlyReads>,
}

impl<'a> ApiSession<'a> {
    pub(crate) fn new(client: &'a Client, base_url: &'a str, bearer: Bearer<'a>) -> Self {
        Self {
            client,
            base_url,
            bearer,
            early: None,
        }
    }

    pub(crate) fn ask_early(self, path: impl AsRef<str>) {
        if let Some(early) = self.early {
            early.add(self.get(path));
        }
    }

    fn request(self, method: reqwest::Method, path: impl AsRef<str>) -> AuthenticatedRequest<'a> {
        AuthenticatedRequest {
            builder: self
                .client
                .request(method, format!("{}{}", self.base_url, path.as_ref())),
            bearer: self.bearer,
            early: self.early,
        }
    }

    pub(crate) fn get(self, path: impl AsRef<str>) -> AuthenticatedRequest<'a> {
        self.request(reqwest::Method::GET, path)
    }

    fn post(self, path: impl AsRef<str>) -> AuthenticatedRequest<'a> {
        self.request(reqwest::Method::POST, path)
    }

    fn put(self, path: impl AsRef<str>) -> AuthenticatedRequest<'a> {
        self.request(reqwest::Method::PUT, path)
    }

    fn patch(self, path: impl AsRef<str>) -> AuthenticatedRequest<'a> {
        self.request(reqwest::Method::PATCH, path)
    }

    fn delete(self, path: impl AsRef<str>) -> AuthenticatedRequest<'a> {
        self.request(reqwest::Method::DELETE, path)
    }
}

pub(crate) struct AuthenticatedRequest<'a> {
    builder: RequestBuilder,
    bearer: Bearer<'a>,
    early: Option<&'a EarlyReads>,
}

impl AuthenticatedRequest<'_> {
    pub(crate) fn query<T: serde::Serialize + ?Sized>(mut self, query: &T) -> Self {
        self.builder = self.builder.query(query);
        self
    }

    fn json<T: serde::Serialize + ?Sized>(mut self, json: &T) -> Self {
        self.builder = self.builder.json(json);
        self
    }

    fn send(self) -> anyhow::Result<Response> {
        let token = self.bearer.current()?;
        let (client, request) = self.builder.bearer_auth(&token).build_split();
        let request = request?;
        let answered = self.early.and_then(|early| early.answer(&request, &token));
        Ok(answered.unwrap_or_else(|| client.execute(request))?)
    }

    fn execute<R: DeserializeOwned>(self, context: impl Into<String>) -> anyhow::Result<R> {
        let context = context.into();
        let response = self.send().with_context(|| context.clone())?;
        decode_json_response(response, &context)
    }
}

pub(crate) struct RepoConfigContext {
    pub config: DomainRepoConfig,
    pub config_hash: String,
    pub lifecycle_state: RepoLifecycleState,
    pub access: RepositoryAccessResponse,
    pub max_push_bytes: Option<u64>,
}

pub fn api_url() -> anyhow::Result<String> {
    crate::context::api_url(
        option_env!("SCOPE_API_URL")
            .or(option_env!("SCOPE_API_PUBLIC_URL"))
            .unwrap_or(DEFAULT_API_URL),
    )
}

pub fn http_client(api_url: &str) -> anyhow::Result<Client> {
    crate::context::validate_api_url(api_url)?;
    http_client_builder()
        .timeout(Duration::from_secs(20))
        .build()
        .context("build HTTP client")
}

pub(crate) fn decode_json_response<T: DeserializeOwned>(
    response: Response,
    context: &str,
) -> anyhow::Result<T> {
    let response = successful_response(response, context)?;
    let body = response_body(response, MAX_RESPONSE_BYTES, context)?;
    serde_json::from_slice(&body).with_context(|| format!("parse {context} response"))
}

pub(crate) fn response_body(
    mut response: Response,
    max_bytes: u64,
    context: &str,
) -> anyhow::Result<Vec<u8>> {
    let mut body = Vec::new();
    response
        .by_ref()
        .take(max_bytes + 1)
        .read_to_end(&mut body)
        .with_context(|| format!("read {context} response"))?;
    if body.len() as u64 > max_bytes {
        anyhow::bail!("{context} response exceeds {max_bytes} bytes");
    }
    Ok(body)
}

pub(crate) fn successful_response(response: Response, context: &str) -> anyhow::Result<Response> {
    if response.status().is_success() {
        return Ok(response);
    }

    let status = response.status();
    let error = response_body(response, MAX_RESPONSE_BYTES, context)
        .ok()
        .and_then(|body| serde_json::from_slice(&body).ok())
        .unwrap_or_else(|| fallback_error_response(status, context));
    Err(CliError::new(terminal_safe_error_response(error)).into())
}

pub(crate) fn terminal_safe_error_response(mut error: ErrorResponse) -> ErrorResponse {
    error.message = terminal_safe(&error.message);
    error.error_reference = error
        .error_reference
        .as_deref()
        .map(terminal_safe)
        .filter(|reference| !reference.is_empty());
    error.instruction = error
        .instruction
        .as_deref()
        .map(terminal_safe)
        .filter(|instruction| !instruction.is_empty());
    error.fields.paths = error
        .fields
        .paths
        .iter()
        .map(|path| terminal_safe(path))
        .filter(|path| !path.is_empty())
        .collect();
    error
}

fn fallback_error_response(status: StatusCode, context: &str) -> ErrorResponse {
    let (code, message, retryable) = match status {
        StatusCode::BAD_REQUEST => (
            ErrorCode::BadRequest,
            format!("Scope rejected the request while trying to {context}"),
            false,
        ),
        StatusCode::UNAUTHORIZED => (
            ErrorCode::Unauthorized,
            "not signed in; run scope login".to_string(),
            false,
        ),
        StatusCode::FORBIDDEN => (
            ErrorCode::Forbidden,
            format!("permission denied while trying to {context}"),
            false,
        ),
        StatusCode::NOT_FOUND => (
            ErrorCode::NotFound,
            format!("the requested Scope resource was not found while trying to {context}"),
            false,
        ),
        StatusCode::CONFLICT => (
            ErrorCode::Conflict,
            format!("Scope state changed while trying to {context}; reload and retry"),
            false,
        ),
        StatusCode::TOO_MANY_REQUESTS => (
            ErrorCode::TooManyRequests,
            format!("Scope is temporarily rate limiting {context}"),
            true,
        ),
        StatusCode::SERVICE_UNAVAILABLE | StatusCode::BAD_GATEWAY | StatusCode::GATEWAY_TIMEOUT => {
            (
                ErrorCode::ServiceUnavailable,
                format!("Scope is temporarily unavailable while trying to {context}"),
                true,
            )
        }
        StatusCode::UPGRADE_REQUIRED => (
            ErrorCode::CliUpgradeRequired,
            format!("{context} requires a newer Scope CLI"),
            false,
        ),
        _ => (
            ErrorCode::Internal,
            format!("Scope could not {context}; retry or contact support if this persists"),
            false,
        ),
    };
    let mut response = ErrorResponse::new(code, message);
    response.retryable = retryable;
    if code == ErrorCode::CliUpgradeRequired {
        response.instruction = Some(format!("Upgrade with `{CLI_INSTALL_COMMAND}`, then retry."));
    }
    response
}

fn terminal_safe(value: &str) -> String {
    crate::display::terminal_text(value.trim())
}

pub fn http_client_builder() -> ClientBuilder {
    rustls::crypto::ring::default_provider()
        .install_default()
        .ok();
    Client::builder().default_headers(cli_identity_headers())
}

fn cli_identity_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(CLI_PROTOCOL_HEADER, HeaderValue::from(CLI_PROTOCOL_VERSION));
    headers.insert(
        CLI_VERSION_HEADER,
        HeaderValue::from_static(crate::build::PACKAGE_VERSION),
    );
    headers.insert(
        CLI_BUILD_HEADER,
        HeaderValue::from_static(crate::build::BUILD_SHA),
    );
    headers
}

pub(crate) fn cli_session_status(
    api: ApiSession<'_>,
) -> anyhow::Result<Option<CliSessionStatusResponse>> {
    let response = api
        .get(routes::CLI_SESSION)
        .send()
        .context("validate saved Scope login")?;
    if response.status() == StatusCode::UNAUTHORIZED {
        return Ok(None);
    }
    decode_json_response(response, "validate saved Scope login").map(Some)
}

pub(crate) enum CliSessionRotation {
    Applied,
    NotApplied,
    SignedOut,
}

pub(crate) fn rotate_cli_session(
    api: ApiSession<'_>,
    proposed_token: &str,
) -> anyhow::Result<CliSessionRotation> {
    let response = api
        .post(routes::CLI_SESSION_ROTATION)
        .json(&CliSessionRotationRequest {
            session_token: proposed_token.to_string(),
        })
        .send()
        .context("rotate Scope CLI session")?;
    match response.status() {
        StatusCode::CONFLICT | StatusCode::BAD_REQUEST => Ok(CliSessionRotation::NotApplied),
        StatusCode::UNAUTHORIZED => Ok(CliSessionRotation::SignedOut),
        _ => {
            successful_response(response, "rotate Scope CLI session")?;
            Ok(CliSessionRotation::Applied)
        }
    }
}

pub(crate) fn revoke_cli_session(api: ApiSession<'_>) -> anyhow::Result<()> {
    let response = api
        .delete(routes::CLI_SESSION)
        .send()
        .context("revoke Scope CLI session")?;
    if response.status() == StatusCode::UNAUTHORIZED {
        return Ok(());
    }

    successful_response(response, "revoke Scope CLI session")?;
    Ok(())
}

pub(crate) fn create_repo(api: ApiSession<'_>, name: String) -> anyhow::Result<CreateRepoResponse> {
    let request = CreateRepoRequest {
        name,
        file_default_zone: None,
        vcs_backend: None,
    };
    api.post(routes::REPOS)
        .json(&request)
        .execute("create Scope repository")
}

pub(crate) fn get_repo(
    api: ApiSession<'_>,
    owner: &str,
    repo: &str,
) -> anyhow::Result<RepoSummaryResponse> {
    api.get(routes::repo(owner, repo))
        .execute(format!("load Scope repo {owner}/{repo}"))
}

pub(crate) fn get_home(
    api: ApiSession<'_>,
    owner: &str,
    repo: &str,
    target: &str,
) -> anyhow::Result<HomeResponse> {
    api.get(routes::repo_home(owner, repo, target))
        .execute(format!("load {target} home for {owner}/{repo}"))
}

pub(crate) fn publish_home(
    api: ApiSession<'_>,
    owner: &str,
    repo: &str,
    target: &str,
    body: &PublishHome,
) -> anyhow::Result<HomeResponse> {
    api.put(routes::repo_home(owner, repo, target))
        .json(body)
        .execute(format!("update {target} home for {owner}/{repo}"))
}

pub(crate) fn get_theme(api: ApiSession<'_>, path: &str) -> anyhow::Result<ThemeResponse> {
    api.get(path).execute("load theme")
}

pub(crate) fn publish_theme(
    api: ApiSession<'_>,
    path: &str,
    body: &PublishTheme,
) -> anyhow::Result<ThemeResponse> {
    api.put(path).json(body).execute("update theme")
}

pub(crate) fn get_repo_config(
    api: ApiSession<'_>,
    owner: &str,
    repo: &str,
) -> anyhow::Result<RepoConfigContext> {
    let response: RepoConfigResponse = api
        .get(routes::repo_config(owner, repo))
        .execute(format!("get repo config for {owner}/{repo}"))?;
    Ok(RepoConfigContext {
        config: response
            .config
            .try_into()
            .context("validate repository config")?,
        config_hash: response.config_hash,
        lifecycle_state: response.lifecycle_state,
        access: response.access,
        max_push_bytes: response.max_push_bytes,
    })
}

pub(crate) fn display_user(user: &UserResponse) -> String {
    if user.email.trim().is_empty() {
        format!("@{}", user.handle)
    } else {
        format!("@{} <{}>", user.handle, user.email)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, net::TcpListener, thread};

    fn compressed_answer(body: &[u8]) -> Response {
        let body = zstd::encode_all(body, 3).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request = crate::test_support::read_http_request(&mut stream).unwrap();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-encoding: zstd\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(&body).unwrap();
            request
        });
        let response = http_client_builder()
            .build()
            .unwrap()
            .get(url)
            .send()
            .unwrap();
        let request = server.join().unwrap().to_ascii_lowercase();
        assert!(request.contains("accept-encoding: zstd\r\n"), "{request}");
        response
    }

    #[test]
    fn a_compressed_answer_is_read_up_to_the_limit_on_its_expanded_size() {
        let body = serde_json::to_vec(&"a".repeat(64 * 1024)).unwrap();
        let size = body.len() as u64;

        let text: String = decode_json_response(compressed_answer(&body), "load").unwrap();
        assert_eq!(text.len(), 64 * 1024);
        assert_eq!(
            response_body(compressed_answer(&body), size, "load").unwrap(),
            body
        );
        let error = response_body(compressed_answer(&body), size - 1, "load").unwrap_err();
        assert!(error.to_string().contains("exceeds"), "{error:#}");
    }
}
