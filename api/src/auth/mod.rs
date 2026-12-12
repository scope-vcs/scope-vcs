pub(crate) mod agent;
pub(crate) mod cache;
pub(crate) mod clerk;
pub(crate) mod cli;
pub(crate) mod scope;

use crate::{auth::scope::optional_scope_user, error::ApiError, state::AppState};
use axum::{
    extract::FromRequestParts,
    http::{HeaderMap, request::Parts},
};
use scope_domain::account::UserAccount;
use sha2::{Digest, Sha256};

const TOKEN_BYTES: usize = 32;
const REPOSITORY_INVITE_TOKEN_PREFIX: &str = "scope_invite_";

pub(crate) fn generate_repository_invite_token() -> Result<(String, String), ApiError> {
    let secret = random_token(
        REPOSITORY_INVITE_TOKEN_PREFIX,
        "failed to generate repository invite token",
    )?;
    let hash = token_hash(&secret);
    Ok((secret, hash))
}

pub(crate) fn random_token(prefix: &str, failure_message: &str) -> Result<String, ApiError> {
    let mut bytes = [0_u8; TOKEN_BYTES];
    getrandom::fill(&mut bytes)
        .map_err(|error| ApiError::internal_message(format!("{failure_message}: {error}")))?;
    Ok(format!("{prefix}{}", hex::encode(bytes)))
}

pub(crate) fn token_hash(secret: &str) -> String {
    let digest = Sha256::digest(secret.as_bytes());
    format!("sha256:{}", hex::encode(digest))
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Viewer(Option<UserAccount>);

impl Viewer {
    pub(crate) async fn resolve(state: &AppState, headers: &HeaderMap) -> Result<Self, ApiError> {
        optional_scope_user(state, headers).await.map(Self)
    }

    pub(crate) fn signed_in(user: UserAccount) -> Self {
        Self(Some(user))
    }

    pub(crate) fn account(&self) -> Option<&UserAccount> {
        self.0.as_ref()
    }

    pub(crate) fn user_id(&self) -> Option<&str> {
        self.account().map(|user| user.id.as_str())
    }
}

impl FromRequestParts<AppState> for Viewer {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        Self::resolve(state, &parts.headers).await
    }
}
