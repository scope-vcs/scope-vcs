mod check_sources;
mod client;
pub(crate) mod config;
mod issues;
mod jobs;
pub(crate) mod pull_requests;
pub(crate) mod push;
mod rate_limit_pauses;
mod repositories;
mod review_signals;
mod reviews;
pub(crate) mod setup_tokens;
pub(crate) mod webhook;

pub(crate) use client::{GitHubRepository, RATE_LIMIT_MESSAGE};
use config::GitHubAppConfig;
pub(crate) use issues::ListedIssue;
use jsonwebtoken::EncodingKey;
pub(crate) use push::GitHubPublishFailure;
pub(crate) use reviews::{GitHubPermissionAnswer, GitHubPullReview, GitHubPullReviewComment};
use setup_tokens::SetupTokenSigner;
use std::{collections::HashMap, sync::Mutex, time::Duration};

const GITHUB_API_URL: &str = "https://api.github.com";
const GITHUB_WEB_URL: &str = "https://github.com";
const GITHUB_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) struct GitHubApp {
    app_id: u64,
    slug: String,
    client_id: String,
    client_secret: String,
    private_key: EncodingKey,
    webhook_secret: String,
    setup_tokens: SetupTokenSigner,
    http: reqwest::Client,
    api_url: String,
    web_url: String,
    oauth_authorize_url: reqwest::Url,
    git_url: String,
    installation_tokens: Mutex<HashMap<u64, client::InstallationToken>>,
    rate_limit_pauses: rate_limit_pauses::RateLimitPauses,
    review_thread_pauses: rate_limit_pauses::RateLimitPauses,
}

impl GitHubApp {
    pub(crate) fn from_env() -> anyhow::Result<Option<Self>> {
        let Some(config) = GitHubAppConfig::from_env()? else {
            tracing::info!("the Scope GitHub App is not configured; GitHub connections are off");
            return Ok(None);
        };
        Self::new(config, GITHUB_API_URL, GITHUB_WEB_URL, GITHUB_WEB_URL).map(Some)
    }

    pub(crate) fn new(
        config: GitHubAppConfig,
        api_url: &str,
        web_url: &str,
        git_url: &str,
    ) -> anyhow::Result<Self> {
        let private_key =
            EncodingKey::from_rsa_pem(config.private_key.as_bytes()).map_err(|error| {
                anyhow::anyhow!(
                    "{} is not an RSA private key in PEM form: {error}",
                    config::SCOPE_GITHUB_APP_PRIVATE_KEY_ENV
                )
            })?;
        let web_url = web_url.trim_end_matches('/').to_string();
        let oauth_authorize_url = reqwest::Url::parse(&format!("{web_url}/login/oauth/authorize"))?;
        Ok(Self {
            app_id: config.app_id,
            setup_tokens: SetupTokenSigner::from_client_secret(&config.client_secret),
            slug: config.slug,
            client_id: config.client_id,
            client_secret: config.client_secret,
            private_key,
            webhook_secret: config.webhook_secret,
            http: reqwest::Client::builder()
                .timeout(GITHUB_REQUEST_TIMEOUT)
                .user_agent("Scope")
                .build()?,
            api_url: api_url.trim_end_matches('/').to_string(),
            web_url,
            oauth_authorize_url,
            git_url: git_url.trim_end_matches('/').to_string(),
            installation_tokens: Mutex::default(),
            review_thread_pauses: rate_limit_pauses::RateLimitPauses::new(std::sync::Arc::new(
                crate::persistence::unix_now,
            )),
            rate_limit_pauses: rate_limit_pauses::RateLimitPauses::new(std::sync::Arc::new(
                crate::persistence::unix_now,
            )),
        })
    }

    #[cfg(test)]
    pub(crate) fn with_rate_limit_clock(mut self, now_unix: rate_limit_pauses::UnixClock) -> Self {
        self.review_thread_pauses = rate_limit_pauses::RateLimitPauses::new(now_unix.clone());
        self.rate_limit_pauses = rate_limit_pauses::RateLimitPauses::new(now_unix);
        self
    }

    pub(crate) fn setup_tokens(&self) -> &SetupTokenSigner {
        &self.setup_tokens
    }

    pub(crate) fn authorize_url(&self, state: &str, redirect_uri: &str) -> String {
        let mut url = self.oauth_authorize_url.clone();
        url.query_pairs_mut()
            .append_pair("client_id", &self.client_id)
            .append_pair("state", state)
            .append_pair("redirect_uri", redirect_uri);
        url.into()
    }

    pub(crate) fn install_url(&self) -> String {
        format!("{}/apps/{}/installations/new", self.web_url, self.slug)
    }

    pub(crate) fn webhook_signature_matches(&self, signature: Option<&str>, body: &[u8]) -> bool {
        webhook::signature_matches(self.webhook_secret.as_bytes(), signature, body)
    }
}

impl crate::state::AppState {
    pub(crate) fn github_app(&self) -> Result<&GitHubApp, crate::error::ApiError> {
        self.github.as_deref().ok_or_else(|| {
            crate::error::ApiError::not_found("GitHub is not configured on this server")
        })
    }
}
