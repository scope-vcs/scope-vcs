use crate::error::ApiError;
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
