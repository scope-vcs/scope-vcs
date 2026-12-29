use crate::{
    auth::clerk::AudienceClaim,
    config::{CLERK_SECRET_KEY_ENV, non_empty_env},
};
use serde::Deserialize;
use std::{sync::Arc, time::Duration};

pub(crate) const CLERK_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

const CLERK_USERS_URL: &str = "https://api.clerk.com/v1/users";
const CLERK_OAUTH_APPLICATIONS_URL: &str = "https://api.clerk.com/v1/oauth_applications";
const CLERK_OAUTH_TOKEN_VERIFY_URL: &str =
    "https://api.clerk.com/v1/oauth_applications/access_tokens/verify";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ClerkOAuthAccessToken {
    pub(crate) client_id: String,
    pub(crate) subject: String,
    pub(crate) scopes: Vec<String>,
    pub(crate) audiences: Vec<String>,
    pub(crate) expires_at_unix: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ClerkOAuthTokenCheck {
    Active(ClerkOAuthAccessToken),
    Inactive,
    Unavailable(String),
}

#[derive(Deserialize)]
struct VerifiedOAuthAccessToken {
    client_id: String,
    subject: String,
    #[serde(default)]
    scopes: Vec<String>,
    #[serde(default)]
    aud: Option<AudienceClaim>,
    revoked: bool,
    expired: bool,
    #[serde(default, alias = "exp")]
    expiration: Option<u64>,
}

#[derive(Deserialize)]
struct OAuthApplications {
    data: Vec<OAuthApplication>,
}

#[derive(Deserialize)]
struct OAuthApplication {
    client_id: String,
    name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ClerkUserDeletion {
    Deleted,
    Retry(String),
}

#[derive(Clone)]
pub(crate) enum ClerkBackend {
    Api(Arc<ClerkBackendApi>),
    Unconfigured,
    #[cfg(test)]
    Scripted(Arc<ScriptedClerkBackend>),
}

pub(crate) struct ClerkBackendApi {
    client: reqwest::Client,
    secret_key: String,
}

impl ClerkBackend {
    pub(crate) fn from_env() -> Self {
        let Some(secret_key) = non_empty_env(CLERK_SECRET_KEY_ENV) else {
            tracing::warn!(
                "{CLERK_SECRET_KEY_ENV} is not set; deleted accounts keep their Clerk users and agent tokens cannot be verified until it is"
            );
            return Self::Unconfigured;
        };
        #[expect(clippy::expect_used)]
        let client = reqwest::Client::builder()
            .timeout(CLERK_REQUEST_TIMEOUT)
            .build()
            .expect("the Clerk HTTP client uses a static, valid configuration");
        Self::Api(Arc::new(ClerkBackendApi { client, secret_key }))
    }

    pub(crate) async fn delete_user(&self, clerk_user_id: &str) -> ClerkUserDeletion {
        match self {
            Self::Api(api) => api.delete_user(clerk_user_id).await,
            Self::Unconfigured => {
                ClerkUserDeletion::Retry(format!("{CLERK_SECRET_KEY_ENV} is not set"))
            }
            #[cfg(test)]
            Self::Scripted(clerk) => clerk.delete_user(clerk_user_id),
        }
    }

    pub(crate) async fn verify_oauth_access_token(&self, token: &str) -> ClerkOAuthTokenCheck {
        match self {
            Self::Api(api) => api.verify_oauth_access_token(token).await,
            Self::Unconfigured => {
                ClerkOAuthTokenCheck::Unavailable(format!("{CLERK_SECRET_KEY_ENV} is not set"))
            }
            #[cfg(test)]
            Self::Scripted(clerk) => clerk.verify_oauth_access_token(token).await,
        }
    }

    pub(crate) async fn oauth_application_name(
        &self,
        client_id: &str,
    ) -> Result<Option<String>, String> {
        match self {
            Self::Api(api) => api.oauth_application_name(client_id).await,
            Self::Unconfigured => Err(format!("{CLERK_SECRET_KEY_ENV} is not set")),
            #[cfg(test)]
            Self::Scripted(clerk) => Ok(clerk
                .oauth_application_names
                .lock()
                .unwrap()
                .get(client_id)
                .cloned()),
        }
    }
}

impl ClerkBackendApi {
    async fn delete_user(&self, clerk_user_id: &str) -> ClerkUserDeletion {
        #[expect(clippy::expect_used)]
        let mut url = reqwest::Url::parse(CLERK_USERS_URL)
            .expect("the constant Clerk users URL is a valid absolute URL");
        #[expect(clippy::expect_used)]
        url.path_segments_mut()
            .expect("the constant Clerk users URL is a base with a path")
            .push(clerk_user_id);
        match scope_service_runtime::outbound_http::send_traced(
            self.client.delete(url).bearer_auth(&self.secret_key),
            "/v1/users/{user_id}",
        )
        .await
        {
            Ok(response) => classify_clerk_response(response.status().as_u16()),
            Err(error) => {
                ClerkUserDeletion::Retry(format!("Clerk was unreachable: {}", error.without_url()))
            }
        }
    }
}

impl ClerkBackendApi {
    async fn verify_oauth_access_token(&self, token: &str) -> ClerkOAuthTokenCheck {
        let response = match scope_service_runtime::outbound_http::send_traced(
            self.client
                .post(CLERK_OAUTH_TOKEN_VERIFY_URL)
                .bearer_auth(&self.secret_key)
                .json(&serde_json::json!({ "access_token": token })),
            "/v1/oauth_applications/access_tokens/verify",
        )
        .await
        {
            Ok(response) => response,
            Err(error) => {
                return ClerkOAuthTokenCheck::Unavailable(format!(
                    "Clerk was unreachable: {}",
                    error.without_url()
                ));
            }
        };
        let status = response.status().as_u16();
        match status {
            200 => match response.json::<serde_json::Value>().await {
                Ok(body) => verified_token_check(body),
                Err(error) => ClerkOAuthTokenCheck::Unavailable(format!(
                    "Clerk answered an unreadable token: {error}"
                )),
            },
            400 | 404 | 422 => ClerkOAuthTokenCheck::Inactive,
            _ => ClerkOAuthTokenCheck::Unavailable(format!("Clerk answered {status}")),
        }
    }
}

impl ClerkBackendApi {
    async fn oauth_application_name(&self, client_id: &str) -> Result<Option<String>, String> {
        let identified_by_url = client_id.starts_with("https://").to_string();
        #[expect(clippy::expect_used)]
        let url = reqwest::Url::parse_with_params(
            CLERK_OAUTH_APPLICATIONS_URL,
            [
                ("name_query", client_id),
                ("limit", "100"),
                ("client_id_metadata_document", &identified_by_url),
            ],
        )
        .expect("the constant Clerk OAuth applications URL is a valid absolute URL");
        let response = scope_service_runtime::outbound_http::send_traced(
            self.client.get(url).bearer_auth(&self.secret_key),
            "/v1/oauth_applications",
        )
        .await
        .map_err(|error| format!("Clerk was unreachable: {}", error.without_url()))?;
        let status = response.status().as_u16();
        if status != 200 {
            return Err(format!("Clerk answered {status}"));
        }
        let applications = response
            .json::<OAuthApplications>()
            .await
            .map_err(|error| {
                format!(
                    "Clerk answered unreadable applications: {}",
                    error.without_url()
                )
            })?;
        Ok(applications
            .data
            .into_iter()
            .find(|application| application.client_id == client_id)
            .map(|application| application.name))
    }
}

fn verified_token_check(body: serde_json::Value) -> ClerkOAuthTokenCheck {
    if body.get("active") == Some(&serde_json::Value::Bool(false)) {
        return ClerkOAuthTokenCheck::Inactive;
    }
    match serde_json::from_value::<VerifiedOAuthAccessToken>(body) {
        Ok(token) => token.into_check(),
        Err(error) => ClerkOAuthTokenCheck::Unavailable(format!(
            "Clerk answered an unreadable token: {error}"
        )),
    }
}

impl VerifiedOAuthAccessToken {
    fn into_check(self) -> ClerkOAuthTokenCheck {
        if self.revoked || self.expired {
            return ClerkOAuthTokenCheck::Inactive;
        }
        ClerkOAuthTokenCheck::Active(ClerkOAuthAccessToken {
            client_id: self.client_id,
            subject: self.subject,
            scopes: self.scopes,
            audiences: match self.aud {
                Some(AudienceClaim::One(audience)) => vec![audience],
                Some(AudienceClaim::Many(audiences)) => audiences,
                None => Vec::new(),
            },
            expires_at_unix: self.expiration.map(unix_seconds),
        })
    }
}

fn unix_seconds(timestamp: u64) -> u64 {
    if timestamp >= 10_000_000_000 {
        timestamp / 1_000
    } else {
        timestamp
    }
}

fn classify_clerk_response(status: u16) -> ClerkUserDeletion {
    match status {
        200..=299 | 404 => ClerkUserDeletion::Deleted,
        _ => ClerkUserDeletion::Retry(format!("Clerk answered {status}")),
    }
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct ScriptedClerkBackend {
    pub(crate) scripted: std::sync::Mutex<std::collections::VecDeque<ClerkUserDeletion>>,
    pub(crate) attempts: std::sync::Mutex<Vec<String>>,
    pub(crate) oauth_tokens:
        std::sync::Mutex<std::collections::HashMap<String, ClerkOAuthTokenCheck>>,
    pub(crate) oauth_checks: std::sync::Mutex<Vec<String>>,
    pub(crate) oauth_application_names: std::sync::Mutex<std::collections::HashMap<String, String>>,
    pub(crate) oauth_replies: tokio::sync::Mutex<()>,
}

#[cfg(test)]
impl ScriptedClerkBackend {
    fn delete_user(&self, clerk_user_id: &str) -> ClerkUserDeletion {
        self.attempts
            .lock()
            .unwrap()
            .push(clerk_user_id.to_string());
        self.scripted
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(ClerkUserDeletion::Deleted)
    }

    async fn verify_oauth_access_token(&self, token: &str) -> ClerkOAuthTokenCheck {
        self.oauth_checks.lock().unwrap().push(token.to_string());
        let answer = self
            .oauth_tokens
            .lock()
            .unwrap()
            .get(token)
            .cloned()
            .unwrap_or(ClerkOAuthTokenCheck::Inactive);
        let _reply = self.oauth_replies.lock().await;
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_inactive_verification_is_an_invalid_token_not_an_outage() {
        assert_eq!(
            verified_token_check(serde_json::json!({ "active": false })),
            ClerkOAuthTokenCheck::Inactive
        );
    }

    #[test]
    fn a_missing_user_counts_as_deleted_and_anything_else_is_retried() {
        for status in [200, 404] {
            assert_eq!(classify_clerk_response(status), ClerkUserDeletion::Deleted);
        }
        for status in [401, 422, 429, 503] {
            assert!(matches!(
                classify_clerk_response(status),
                ClerkUserDeletion::Retry(_)
            ));
        }
    }
}
