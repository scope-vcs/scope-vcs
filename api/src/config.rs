use std::path::{Path as FsPath, PathBuf};

use scope_git::{DEFAULT_GIT_STORAGE_MAX_OBJECT_BYTES, GitStorageLimits};
use scope_postgres::db::{DEFAULT_METADATA_POOL_MAX_CONNECTIONS, MetadataPoolConfig};

pub(crate) const SCOPE_APP_ORIGIN_ENV: &str = "SCOPE_APP_ORIGIN";
pub(crate) const SCOPE_API_PUBLIC_URL_ENV: &str = "SCOPE_API_PUBLIC_URL";
pub(crate) const DATABASE_URL_ENV: &str = "DATABASE_URL";
pub(crate) const SCOPE_DATABASE_MAX_CONNECTIONS_ENV: &str = "SCOPE_DATABASE_MAX_CONNECTIONS";
pub(crate) const SCOPE_DIRECT_DATABASE_URL_ENV: &str = "SCOPE_DIRECT_DATABASE_URL";
pub(crate) const SCOPE_READ_DATABASE_URL_ENV: &str = "SCOPE_READ_DATABASE_URL";
pub(crate) const SCOPE_READ_DATABASE_MAX_CONNECTIONS_ENV: &str =
    "SCOPE_READ_DATABASE_MAX_CONNECTIONS";
pub(crate) const SCOPE_DATABASE_STATEMENT_CACHE_CAPACITY_ENV: &str =
    "SCOPE_DATABASE_STATEMENT_CACHE_CAPACITY";
pub(crate) const SCOPE_RUNTIME_ROLE_ENV: &str = "SCOPE_RUNTIME_ROLE";
pub(crate) const SCOPE_REPO_ROOT_ENV: &str = "SCOPE_REPO_ROOT";
pub(crate) const SCOPE_DATA_DIR_ENV: &str = "SCOPE_DATA_DIR";
pub(crate) const SCOPE_OBJECT_ENCRYPTION_KEY_ENV: &str = "SCOPE_OBJECT_ENCRYPTION_KEY";
pub(crate) const SCOPE_OBJECT_STORE_MAX_BYTES_ENV: &str = "SCOPE_OBJECT_STORE_MAX_BYTES";
pub(crate) const SCOPE_GIT_CACHE_MAX_BYTES_ENV: &str = "SCOPE_GIT_CACHE_MAX_BYTES";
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
pub(crate) const RECEIVE_PACK_STAGING_BYTES: usize = 16;
pub(crate) const GIT_UPLOAD_PACK: &str = "git-upload-pack";
pub(crate) const GIT_RECEIVE_PACK: &str = "git-receive-pack";
pub(crate) const DEFAULT_GIT_CACHE_MAX_BYTES: usize = 10 * 1024 * 1024 * 1024;
pub(crate) const AWAITING_FIRST_PUSH_GIT_ERROR: &str = "repo is awaiting its first push";
pub(crate) const MAX_RECEIVE_PACK_BYTES: usize = 512 * 1024 * 1024;
pub(crate) const MAX_UPLOAD_PACK_BYTES: usize = 64 * 1024 * 1024;
pub(crate) const MAX_PENDING_IMPORT_BLOB_BYTES: usize = 25 * 1024 * 1024;

pub(crate) fn git_public_url_from_env(local_fallback: Option<&str>) -> anyhow::Result<String> {
    git_public_url(env_var(SCOPE_API_PUBLIC_URL_ENV)?, local_fallback)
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

pub(crate) fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

pub(crate) fn git_storage_limits_from_env() -> anyhow::Result<GitStorageLimits> {
    let max_object_bytes = parse_usize_env(
        SCOPE_OBJECT_STORE_MAX_BYTES_ENV,
        DEFAULT_GIT_STORAGE_MAX_OBJECT_BYTES,
    )?;
    GitStorageLimits::new(max_object_bytes).map_err(anyhow::Error::from)
}

pub(crate) fn git_cache_max_bytes_from_env() -> anyhow::Result<usize> {
    let bytes = parse_usize_env(SCOPE_GIT_CACHE_MAX_BYTES_ENV, DEFAULT_GIT_CACHE_MAX_BYTES)?;
    if bytes == 0 {
        anyhow::bail!("{SCOPE_GIT_CACHE_MAX_BYTES_ENV} must be greater than zero");
    }
    Ok(bytes)
}

pub(crate) fn metadata_pool_config_from_env() -> anyhow::Result<MetadataPoolConfig> {
    metadata_pool_config(env_var)
}

pub(crate) fn env_var(name: &str) -> anyhow::Result<Option<String>> {
    match std::env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => anyhow::bail!("{name} must be valid Unicode"),
    }
}

fn metadata_pool_config(
    env: impl Fn(&str) -> anyhow::Result<Option<String>>,
) -> anyhow::Result<MetadataPoolConfig> {
    let url = |name| -> anyhow::Result<Option<String>> {
        Ok(env(name)?.filter(|value| !value.trim().is_empty()))
    };
    let positive = |name| -> anyhow::Result<Option<usize>> {
        let value = parse_usize(name, env(name)?)?;
        if value == Some(0) {
            anyhow::bail!("{name} must be greater than zero");
        }
        Ok(value)
    };
    let connections = |name, default: u32| -> anyhow::Result<u32> {
        positive(name)?.map_or(Ok(default), |value| {
            u32::try_from(value).map_err(|_| anyhow::anyhow!("{name} is too large"))
        })
    };
    let max_connections = connections(
        SCOPE_DATABASE_MAX_CONNECTIONS_ENV,
        DEFAULT_METADATA_POOL_MAX_CONNECTIONS,
    )?;
    Ok(MetadataPoolConfig {
        database_url: url(DATABASE_URL_ENV)?.ok_or_else(|| {
            anyhow::anyhow!("{DATABASE_URL_ENV} is required for Scope metadata storage")
        })?,
        direct_database_url: url(SCOPE_DIRECT_DATABASE_URL_ENV)?,
        read_database_url: url(SCOPE_READ_DATABASE_URL_ENV)?,
        max_connections,
        read_max_connections: connections(
            SCOPE_READ_DATABASE_MAX_CONNECTIONS_ENV,
            max_connections,
        )?,
        statement_cache_capacity: positive(SCOPE_DATABASE_STATEMENT_CACHE_CAPACITY_ENV)?,
    })
}

pub(crate) fn parse_positive_usize_env(name: &str, default: usize) -> anyhow::Result<usize> {
    let value = parse_usize_env(name, default)?;
    if value == 0 {
        anyhow::bail!("{name} must be greater than zero");
    }
    Ok(value)
}

pub(crate) fn parse_usize_env(name: &str, default: usize) -> anyhow::Result<usize> {
    Ok(parse_usize(name, env_var(name)?)?.unwrap_or(default))
}

fn parse_usize(name: &str, value: Option<String>) -> anyhow::Result<Option<usize>> {
    value
        .filter(|value| !value.trim().is_empty())
        .map(|value| {
            value
                .trim()
                .parse::<usize>()
                .map_err(|error| anyhow::anyhow!("{name} must be an integer: {error}"))
        })
        .transpose()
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
    fn metadata_pool_config_separates_pooled_direct_and_replica_connections() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                Ok(pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.to_string()))
            }
        };
        let direct =
            metadata_pool_config(env(&[(DATABASE_URL_ENV, "postgres://primary")])).unwrap();
        assert_eq!(direct.direct_database_url, None);
        assert_eq!(direct.read_database_url, None);
        assert_eq!(
            direct.read_max_connections,
            DEFAULT_METADATA_POOL_MAX_CONNECTIONS
        );
        assert_eq!(direct.statement_cache_capacity, None);

        let pooled = metadata_pool_config(env(&[
            (DATABASE_URL_ENV, "postgres://pgbouncer"),
            (SCOPE_DIRECT_DATABASE_URL_ENV, "postgres://primary"),
            (SCOPE_READ_DATABASE_URL_ENV, "postgres://replica"),
            (SCOPE_DATABASE_MAX_CONNECTIONS_ENV, " 10 "),
            (SCOPE_DATABASE_STATEMENT_CACHE_CAPACITY_ENV, "64"),
        ]))
        .unwrap();
        assert_eq!(pooled.database_url, "postgres://pgbouncer");
        assert_eq!(
            pooled.direct_database_url.as_deref(),
            Some("postgres://primary")
        );
        assert_eq!(
            pooled.read_database_url.as_deref(),
            Some("postgres://replica")
        );
        assert_eq!(
            (pooled.max_connections, pooled.read_max_connections),
            (10, 10)
        );
        assert_eq!(pooled.statement_cache_capacity, Some(64));

        for (invalid, name) in [
            (&[][..], DATABASE_URL_ENV),
            (
                &[
                    (DATABASE_URL_ENV, "postgres://primary"),
                    (SCOPE_READ_DATABASE_MAX_CONNECTIONS_ENV, "0"),
                ][..],
                SCOPE_READ_DATABASE_MAX_CONNECTIONS_ENV,
            ),
            (
                &[
                    (DATABASE_URL_ENV, "postgres://primary"),
                    (SCOPE_DATABASE_STATEMENT_CACHE_CAPACITY_ENV, "off"),
                ][..],
                SCOPE_DATABASE_STATEMENT_CACHE_CAPACITY_ENV,
            ),
            (
                &[
                    (DATABASE_URL_ENV, "postgres://primary"),
                    (SCOPE_DATABASE_STATEMENT_CACHE_CAPACITY_ENV, "0"),
                ][..],
                SCOPE_DATABASE_STATEMENT_CACHE_CAPACITY_ENV,
            ),
        ] {
            let error = metadata_pool_config(env(invalid)).err().unwrap();
            assert!(error.to_string().contains(name), "{error}");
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
