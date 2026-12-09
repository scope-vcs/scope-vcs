use crate::{auth::StoredCliSession, error::CliError};
use anyhow::Context;
use reqwest::{
    StatusCode,
    blocking::{Client, ClientBuilder, RequestBuilder, Response},
    header::{HeaderMap, HeaderValue},
};
pub use scope_api_contract::routes::{
    cli_browser_login_exchange as cli_browser_login_exchange_path,
    cli_device_login_poll as cli_device_login_poll_path,
};
pub use scope_api_contract::*;
use scope_domain::{repo_config::RepoConfig as DomainRepoConfig, views::ViewId as DomainViewId};
use serde::de::DeserializeOwned;
use std::time::Duration;

mod history;
mod request_attachments;
mod requests;
pub use history::*;
pub use request_attachments::*;
pub use requests::*;

const DEFAULT_API_URL: &str = "https://api.scopevcs.com";

pub struct AuthenticatedSession {
    pub credentials: StoredCliSession,
    pub user: UserResponse,
}

impl AuthenticatedSession {
    pub fn api(&self) -> ApiSession<'_> {
        self.credentials.api()
    }
}

#[derive(Clone, Copy)]
pub enum Bearer<'a> {
    Stored(&'a StoredCliSession),
    Issued(&'a str),
}

impl Bearer<'_> {
    pub fn current(self) -> anyhow::Result<String> {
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
}

impl<'a> ApiSession<'a> {
    pub fn new(client: &'a Client, base_url: &'a str, bearer: Bearer<'a>) -> Self {
        Self {
            client,
            base_url,
            bearer,
        }
    }

    fn request(self, method: reqwest::Method, path: impl AsRef<str>) -> AuthenticatedRequest<'a> {
        AuthenticatedRequest {
            builder: self
                .client
                .request(method, format!("{}{}", self.base_url, path.as_ref())),
            bearer: self.bearer,
        }
    }
}

pub(crate) struct AuthenticatedRequest<'a> {
    builder: RequestBuilder,
    bearer: Bearer<'a>,
}

impl AuthenticatedRequest<'_> {
    fn query<T: serde::Serialize + ?Sized>(mut self, query: &T) -> Self {
        self.builder = self.builder.query(query);
        self
    }

    fn json<T: serde::Serialize + ?Sized>(mut self, json: &T) -> Self {
        self.builder = self.builder.json(json);
        self
    }

    fn send(self) -> anyhow::Result<Response> {
        Ok(self.builder.bearer_auth(self.bearer.current()?).send()?)
    }
}

pub struct CreatePushIntentParams<'a> {
    pub owner: &'a str,
    pub repo: &'a str,
    pub head_oid: &'a str,
    pub base_config_hash: Option<&'a str>,
    pub config: Option<&'a DomainRepoConfig>,
    pub view: &'a DomainViewId,
}

pub struct RepoConfigContext {
    pub config: DomainRepoConfig,
    pub config_hash: String,
    pub lifecycle_state: RepoLifecycleState,
    pub access: RepositoryAccessResponse,
    pub head_oid: Option<String>,
    pub vcs_backend: VcsBackend,
}

pub fn api_url() -> anyhow::Result<String> {
    crate::context::api_url(
        option_env!("SCOPE_API_URL")
            .or(option_env!("SCOPE_API_PUBLIC_URL"))
            .unwrap_or(DEFAULT_API_URL),
    )
}

pub fn http_client() -> anyhow::Result<Client> {
    crate::context::validate_api_url(&api_url()?)?;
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
    response
        .json()
        .with_context(|| format!("parse {context} response"))
}

fn execute<R: DeserializeOwned>(
    request: AuthenticatedRequest<'_>,
    context: String,
) -> anyhow::Result<R> {
    let response = request.send().with_context(|| context.clone())?;
    decode_json_response(response, &context)
}

pub(crate) fn successful_response(response: Response, context: &str) -> anyhow::Result<Response> {
    if response.status().is_success() {
        return Ok(response);
    }

    let status = response.status();
    let error = response
        .json::<ErrorResponse>()
        .unwrap_or_else(|_| fallback_error_response(status, context));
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

pub fn cli_session_status(api: ApiSession<'_>) -> anyhow::Result<Option<CliSessionStatusResponse>> {
    let response = api
        .request(reqwest::Method::GET, routes::CLI_SESSION)
        .send()
        .context("validate saved Scope login")?;
    if response.status() == StatusCode::UNAUTHORIZED {
        return Ok(None);
    }
    decode_json_response(response, "validate saved Scope login").map(Some)
}

pub enum CliSessionRotation {
    Applied,
    NotApplied,
    SignedOut,
}

pub fn rotate_cli_session(
    api: ApiSession<'_>,
    proposed_token: &str,
) -> anyhow::Result<CliSessionRotation> {
    let response = api
        .request(reqwest::Method::POST, routes::CLI_SESSION_ROTATION)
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

pub fn revoke_cli_session(api: ApiSession<'_>) -> anyhow::Result<()> {
    let response = api
        .request(reqwest::Method::DELETE, routes::CLI_SESSION)
        .send()
        .context("revoke Scope CLI session")?;
    if response.status() == StatusCode::UNAUTHORIZED {
        return Ok(());
    }

    successful_response(response, "revoke Scope CLI session")?;
    Ok(())
}

pub fn create_repo(api: ApiSession<'_>, name: String) -> anyhow::Result<CreateRepoResponse> {
    let request = CreateRepoRequest {
        name,
        file_default_zone: None,
        vcs_backend: None,
    };
    execute(
        api.request(reqwest::Method::POST, routes::REPOS)
            .json(&request),
        "create Scope repository".to_string(),
    )
}

pub fn get_repo(
    api: ApiSession<'_>,
    owner: &str,
    repo: &str,
) -> anyhow::Result<RepoSummaryResponse> {
    execute(
        api.request(reqwest::Method::GET, routes::repo(owner, repo)),
        format!("load Scope repo {owner}/{repo}"),
    )
}

pub fn get_repo_config(
    api: ApiSession<'_>,
    owner: &str,
    repo: &str,
) -> anyhow::Result<RepoConfigContext> {
    let response: RepoConfigResponse = execute(
        api.request(reqwest::Method::GET, routes::repo_config(owner, repo)),
        format!("get repo config for {owner}/{repo}"),
    )?;
    Ok(RepoConfigContext {
        config: response
            .config
            .try_into()
            .context("validate repository config")?,
        config_hash: response.config_hash,
        lifecycle_state: response.lifecycle_state,
        access: response.access,
        head_oid: response.head_oid,
        vcs_backend: response.vcs_backend,
    })
}

pub fn create_push_intent(
    api: ApiSession<'_>,
    params: CreatePushIntentParams<'_>,
) -> anyhow::Result<CreatePushIntentResponse> {
    execute(
        api.request(
            reqwest::Method::POST,
            routes::repo_push_intents(params.owner, params.repo),
        )
        .json(&CreatePushIntentRequest {
            head_oid: params.head_oid.to_string(),
            base_config_hash: params.base_config_hash.map(str::to_string),
            config: params.config.cloned().map(Into::into),
            view: params.view.clone().into(),
        }),
        format!("create push intent for {}/{}", params.owner, params.repo),
    )
}

pub fn display_user(user: &UserResponse) -> String {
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

    #[test]
    fn shared_http_client_sends_cli_compatibility_identity() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request = crate::test_support::read_http_request(&mut stream).unwrap();
            stream
                .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .unwrap();
            request
        });

        let response = http_client()
            .unwrap()
            .get(format!("http://{address}/identity"))
            .send()
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);

        let request = server.join().unwrap().to_ascii_lowercase();
        assert!(request.contains(&format!("x-scope-cli-protocol: {CLI_PROTOCOL_VERSION}\r\n")));
        assert!(request.contains(&format!(
            "x-scope-cli-version: {}\r\n",
            crate::build::PACKAGE_VERSION
        )));
        assert!(request.contains(&format!(
            "x-scope-cli-build: {}\r\n",
            crate::build::BUILD_SHA
        )));
    }
}
