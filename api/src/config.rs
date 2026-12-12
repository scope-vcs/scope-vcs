use std::path::{Path as FsPath, PathBuf};

use scope_postgres::db::MetadataPoolConfig;
use scope_service_runtime::env;

pub(crate) const SCOPE_APP_ORIGIN_ENV: &str = "SCOPE_APP_ORIGIN";
pub(crate) const SCOPE_API_PUBLIC_URL_ENV: &str = "SCOPE_API_PUBLIC_URL";
pub(crate) const SCOPE_RUNTIME_ROLE_ENV: &str = "SCOPE_RUNTIME_ROLE";
pub(crate) const SCOPE_REPO_ROOT_ENV: &str = "SCOPE_REPO_ROOT";
pub(crate) const SCOPE_DATA_DIR_ENV: &str = "SCOPE_DATA_DIR";
pub(crate) const SCOPE_OBJECT_ENCRYPTION_KEY_ENV: &str = "SCOPE_OBJECT_ENCRYPTION_KEY";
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
pub(crate) use scope_domain::account::cli_auth::CLI_SESSION_TOKEN_PREFIX;
pub(crate) const GIT_UPLOAD_PACK: &str = "git-upload-pack";
pub(crate) const GIT_RECEIVE_PACK: &str = "git-receive-pack";
pub(crate) const AWAITING_FIRST_PUSH_GIT_ERROR: &str = "repo is awaiting its first push";
pub(crate) const MAX_RECEIVE_PACK_BYTES: usize = 512 * 1024 * 1024;
pub(crate) const MAX_UPLOAD_PACK_BYTES: usize = 64 * 1024 * 1024;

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
    pub(crate) archive: bool,
    pub(crate) evict: bool,
    pub(crate) keep_seqs: u64,
    pub(crate) keep_seconds: i64,
}

impl Default for NativeHistoryWindow {
    fn default() -> Self {
        Self {
            archive: false,
            evict: false,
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
    let archive = env::parse(env::var, "SCOPE_NATIVE_VCS_HISTORY_ARCHIVE")?.unwrap_or(false);
    let evict = env::parse(env::var, "SCOPE_NATIVE_VCS_HISTORY_EVICT")?.unwrap_or(false);
    anyhow::ensure!(
        !evict || archive,
        "native history eviction requires archival"
    );
    tracing::info!(
        archive,
        evict,
        keep_seqs,
        keep_days,
        "native VCS history policy"
    );
    Ok(NativeHistoryWindow {
        archive,
        evict,
        keep_seqs: u64::try_from(keep_seqs)?,
        keep_seconds: i64::try_from(keep_days)?.saturating_mul(24 * 60 * 60),
    })
}

pub(crate) fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RuntimeRole {
    #[default]
    All,
    Api,
    Worker,
}

impl RuntimeRole {
    pub fn from_env() -> anyhow::Result<Self> {
        Self::parse(scope_service_runtime::env::var(SCOPE_RUNTIME_ROLE_ENV)?.as_deref())
    }

    fn parse(value: Option<&str>) -> anyhow::Result<Self> {
        match value
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "" | "all" => Ok(Self::All),
            "api" => Ok(Self::Api),
            "worker" => Ok(Self::Worker),
            other => {
                anyhow::bail!("{SCOPE_RUNTIME_ROLE_ENV} must be all, api, or worker; got {other:?}")
            }
        }
    }

    pub(crate) fn serves_api(self) -> bool {
        self != Self::Worker
    }

    pub(crate) fn runs_workers(self) -> bool {
        self != Self::Api
    }
}

pub(crate) fn public_app_origin(action: &str) -> Result<String, crate::error::ApiError> {
    public_origin(SCOPE_APP_ORIGIN_ENV, LOCAL_APP_ORIGIN, action)
}

pub(crate) fn public_mcp_resource() -> Result<String, crate::error::ApiError> {
    public_origin(SCOPE_API_PUBLIC_URL_ENV, LOCAL_API_ORIGIN, "serve agents")
        .map(|origin| format!("{origin}{}", scope_api_contract::routes::MCP))
}

fn public_origin(env: &str, local: &str, action: &str) -> Result<String, crate::error::ApiError> {
    non_empty_env(env)
        .or_else(|| cfg!(debug_assertions).then(|| local.to_string()))
        .map(|value| value.trim_end_matches('/').to_string())
        .ok_or_else(|| {
            crate::error::ApiError::infrastructure_unavailable(format!(
                "{env} is required to {action}"
            ))
        })
}
