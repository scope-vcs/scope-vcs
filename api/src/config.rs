use std::path::{Path as FsPath, PathBuf};

use scope_postgres::db::MetadataPoolConfig;
use scope_service_runtime::env;

pub(crate) const SCOPE_APP_ORIGIN_ENV: &str = "SCOPE_APP_ORIGIN";
pub(crate) const SCOPE_API_PUBLIC_URL_ENV: &str = "SCOPE_API_PUBLIC_URL";
pub(crate) const SCOPE_RUNTIME_ROLE_ENV: &str = "SCOPE_RUNTIME_ROLE";
pub(crate) const SCOPE_REPO_ROOT_ENV: &str = "SCOPE_REPO_ROOT";
pub(crate) const SCOPE_DATA_DIR_ENV: &str = "SCOPE_DATA_DIR";
pub(crate) const SCOPE_OBJECT_ENCRYPTION_KEY_ENV: &str = "SCOPE_OBJECT_ENCRYPTION_KEY";
pub(crate) const SCOPE_OBJECT_STORE_MAX_BYTES_ENV: &str = "SCOPE_OBJECT_STORE_MAX_BYTES";
pub(crate) const SCOPE_NATIVE_VCS_HISTORY_KEEP_SEQS_ENV: &str =
    "SCOPE_NATIVE_VCS_HISTORY_KEEP_SEQS";
pub(crate) const SCOPE_NATIVE_VCS_HISTORY_KEEP_DAYS_ENV: &str =
    "SCOPE_NATIVE_VCS_HISTORY_KEEP_DAYS";
pub(crate) const DEFAULT_NATIVE_VCS_HISTORY_KEEP_SEQS: usize = 10_000;
pub(crate) const DEFAULT_NATIVE_VCS_HISTORY_KEEP_DAYS: usize = 30;
pub(crate) const CLERK_ISSUER_ENV: &str = "CLERK_ISSUER";
pub(crate) const CLERK_JWKS_URL_ENV: &str = "CLERK_JWKS_URL";
pub(crate) const CLERK_AUTHORIZED_PARTIES_ENV: &str = "CLERK_AUTHORIZED_PARTIES";
pub(crate) const CLERK_AUDIENCE_ENV: &str = "CLERK_AUDIENCE";
pub(crate) const CLERK_SECRET_KEY_ENV: &str = "CLERK_SECRET_KEY";
pub(crate) const DEFAULT_CLERK_AUDIENCE: &str = "scope-api";
pub(crate) const LOCAL_APP_ORIGIN: &str = "http://localhost:3000";
pub(crate) const LOCAL_API_ORIGIN: &str = "http://localhost:8080";
pub(crate) const FIRST_PUSH_TOKEN_PREFIX: &str = "scope_fp_";
pub(crate) const GIT_PUSH_TOKEN_PREFIX: &str = "scope_git_";
pub(crate) use scope_domain::account::cli_auth::CLI_SESSION_TOKEN_PREFIX;
pub(crate) const GIT_UPLOAD_PACK: &str = "git-upload-pack";
pub(crate) const GIT_RECEIVE_PACK: &str = "git-receive-pack";
pub(crate) const AWAITING_FIRST_PUSH_GIT_ERROR: &str = "repo is awaiting its first push";
pub(crate) const MAX_RECEIVE_PACK_BYTES: usize = 512 * 1024 * 1024;
pub(crate) const MAX_UPLOAD_PACK_BYTES: usize = 64 * 1024 * 1024;
pub(crate) const DEFAULT_MAX_OBJECT_BYTES: usize = 128 * 1024 * 1024;

pub(crate) fn git_public_url_from_env(local_fallback: Option<&str>) -> anyhow::Result<String> {
    git_public_url(env::var(SCOPE_API_PUBLIC_URL_ENV)?, local_fallback)
}

fn git_public_url(
    configured: Option<String>,
    local_fallback: Option<&str>,
) -> anyhow::Result<String> {
    configured
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or(local_fallback)
        .map(|value| value.trim_end_matches('/').to_string())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "{SCOPE_API_PUBLIC_URL_ENV} is required to create repository Git remote metadata"
            )
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NativeHistoryWindow {
    pub(crate) keep_seqs: u64,
    pub(crate) keep_seconds: i64,
}

impl Default for NativeHistoryWindow {
    fn default() -> Self {
        Self {
            keep_seqs: DEFAULT_NATIVE_VCS_HISTORY_KEEP_SEQS as u64,
            keep_seconds: (DEFAULT_NATIVE_VCS_HISTORY_KEEP_DAYS as i64) * 24 * 60 * 60,
        }
    }
}

pub(crate) fn native_vcs_history_window_from_env() -> anyhow::Result<NativeHistoryWindow> {
    let keep_seqs = parse_positive_usize_env(
        SCOPE_NATIVE_VCS_HISTORY_KEEP_SEQS_ENV,
        DEFAULT_NATIVE_VCS_HISTORY_KEEP_SEQS,
    )?;
    let keep_days = parse_usize_env(
        SCOPE_NATIVE_VCS_HISTORY_KEEP_DAYS_ENV,
        DEFAULT_NATIVE_VCS_HISTORY_KEEP_DAYS,
    )?;
    Ok(NativeHistoryWindow {
        keep_seqs: u64::try_from(keep_seqs)?,
        keep_seconds: i64::try_from(keep_days)?.saturating_mul(24 * 60 * 60),
    })
}

pub(crate) fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

pub(crate) fn max_object_bytes_from_env() -> anyhow::Result<usize> {
    parse_positive_usize_env(SCOPE_OBJECT_STORE_MAX_BYTES_ENV, DEFAULT_MAX_OBJECT_BYTES)
}

pub(crate) fn metadata_pool_config_from_env() -> anyhow::Result<MetadataPoolConfig> {
    env::metadata_pool_config(env::var)
}

pub(crate) fn parse_positive_usize_env(name: &str, default: usize) -> anyhow::Result<usize> {
    env::positive_usize(env::var, name, default)
}

pub(crate) fn parse_usize_env(name: &str, default: usize) -> anyhow::Result<usize> {
    Ok(env::parse(env::var, name)?.unwrap_or(default))
}

pub(crate) fn data_dir(repo_root: &FsPath) -> PathBuf {
    non_empty_env(SCOPE_DATA_DIR_ENV)
        .map(|value| {
            let path = PathBuf::from(value);
            if path.is_absolute() {
                path
            } else {
                repo_root.join(path)
            }
        })
        .unwrap_or_else(|| repo_root.join(".scope"))
}

pub(crate) fn git_repo_root() -> PathBuf {
    if let Some(root) = non_empty_env(SCOPE_REPO_ROOT_ENV) {
        return PathBuf::from(root);
    }

    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_git_public_url_is_required() {
        for configured in [None, Some(String::new()), Some(" \t\n".to_string())] {
            let error = git_public_url(configured, None).unwrap_err();
            assert!(error.to_string().contains(SCOPE_API_PUBLIC_URL_ENV));
        }
    }

    #[test]
    fn git_public_url_preserves_local_fallback_and_normalizes_configuration() {
        assert_eq!(
            git_public_url(None, Some(LOCAL_API_ORIGIN)).unwrap(),
            LOCAL_API_ORIGIN
        );
        assert_eq!(
            git_public_url(Some(" https://git.scope.example/ ".to_string()), None).unwrap(),
            "https://git.scope.example"
        );
    }
}
