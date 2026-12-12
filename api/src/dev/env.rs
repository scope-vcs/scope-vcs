use crate::config::{
    CLERK_AUTHORIZED_PARTIES_ENV, CLERK_ISSUER_ENV, SCOPE_API_PUBLIC_URL_ENV, SCOPE_APP_ORIGIN_ENV,
    non_empty_env,
};
use crate::env_guard::{require_exact, required};
use crate::seed_user::DevSeedUser;
use scope_domain::account::handles::{normalize_email, normalize_handle};
use scope_postgres::local_dev_database::LocalDevDatabase;
use scope_service_runtime::env::DATABASE_URL;

pub(super) const SCOPE_ENV_ENV: &str = "SCOPE_ENV";
pub(super) const LOCAL_SCOPE_ENV: &str = "local";
pub(super) const SCOPE_DEV_USER_EMAIL_ENV: &str = "SCOPE_DEV_USER_EMAIL";
pub(super) const SCOPE_DEV_USER_HANDLE_ENV: &str = "SCOPE_DEV_USER_HANDLE";
const SCOPE_DEV_TAILNET_API_ORIGIN_ENV: &str = "SCOPE_DEV_TAILNET_API_ORIGIN";

#[derive(Clone, Debug)]
pub(super) struct LocalDevSettings {
    pub(super) database: LocalDevDatabase,
    pub(super) seed_user: DevSeedUser,
}

pub fn is_local_dev_env() -> bool {
    non_empty_env(SCOPE_ENV_ENV).as_deref() == Some(LOCAL_SCOPE_ENV)
}

pub(super) fn validate_local_dev_environment() -> anyhow::Result<LocalDevSettings> {
    let snapshot = DevEnvSnapshot::from_env();
    validate_snapshot(&snapshot)
}

#[derive(Default)]
struct DevEnvSnapshot {
    scope_env: Option<String>,
    database_url: Option<String>,
    app_origin: Option<String>,
    api_public_url: Option<String>,
    tailnet_api_origin: Option<String>,
    clerk_issuer: Option<String>,
    clerk_authorized_parties: Option<String>,
    railway_environment_name: Option<String>,
    railway_project_id: Option<String>,
    dev_user_email: Option<String>,
    dev_user_handle: Option<String>,
}

impl DevEnvSnapshot {
    fn from_env() -> Self {
        Self {
            scope_env: non_empty_env(SCOPE_ENV_ENV),
            database_url: non_empty_env(DATABASE_URL),
            app_origin: non_empty_env(SCOPE_APP_ORIGIN_ENV),
            api_public_url: non_empty_env(SCOPE_API_PUBLIC_URL_ENV),
            tailnet_api_origin: non_empty_env(SCOPE_DEV_TAILNET_API_ORIGIN_ENV),
            clerk_issuer: non_empty_env(CLERK_ISSUER_ENV),
            clerk_authorized_parties: non_empty_env(CLERK_AUTHORIZED_PARTIES_ENV),
            railway_environment_name: non_empty_env("RAILWAY_ENVIRONMENT_NAME"),
            railway_project_id: non_empty_env("RAILWAY_PROJECT_ID"),
            dev_user_email: non_empty_env(SCOPE_DEV_USER_EMAIL_ENV),
            dev_user_handle: non_empty_env(SCOPE_DEV_USER_HANDLE_ENV),
        }
    }
}

fn validate_snapshot(snapshot: &DevEnvSnapshot) -> anyhow::Result<LocalDevSettings> {
    require_exact(
        SCOPE_ENV_ENV,
        snapshot.scope_env.as_deref(),
        LOCAL_SCOPE_ENV,
    )?;
    let app_origin = require_local_origin(SCOPE_APP_ORIGIN_ENV, &snapshot.app_origin, None)?;
    require_local_origin(
        SCOPE_API_PUBLIC_URL_ENV,
        &snapshot.api_public_url,
        snapshot.tailnet_api_origin.as_deref(),
    )?;

    if snapshot.railway_environment_name.is_some() || snapshot.railway_project_id.is_some() {
        anyhow::bail!("{SCOPE_ENV_ENV}=local cannot run with Railway environment variables");
    }

    let database_url = required(DATABASE_URL, &snapshot.database_url)?;
    let database = LocalDevDatabase::parse(database_url)?;

    let clerk_issuer = required(CLERK_ISSUER_ENV, &snapshot.clerk_issuer)?;
    validate_local_clerk_issuer(clerk_issuer)?;

    if let Some(authorized_parties) = snapshot.clerk_authorized_parties.as_deref()
        && !configured_list_contains(authorized_parties, app_origin)
    {
        anyhow::bail!("{CLERK_AUTHORIZED_PARTIES_ENV} must include {app_origin}");
    }

    Ok(LocalDevSettings {
        database,
        seed_user: dev_seed_user(snapshot)?,
    })
}

fn require_local_origin<'a>(
    name: &str,
    value: &'a Option<String>,
    tailnet_origin: Option<&str>,
) -> anyhow::Result<&'a str> {
    let origin = required(name, value)?;
    let allowed = url::Url::parse(origin).is_ok_and(|url| {
        url.origin().ascii_serialization() == origin
            && match (url.scheme(), url.host_str()) {
                ("http", Some("localhost")) => true,
                ("https", Some(host)) => {
                    tailnet_origin == Some(origin) && host.ends_with(".ts.net")
                }
                _ => false,
            }
    });
    if !allowed {
        if tailnet_origin.is_some() {
            anyhow::bail!(
                "{name} must be an http://localhost:<port> origin or match the HTTPS .ts.net origin in {SCOPE_DEV_TAILNET_API_ORIGIN_ENV}"
            );
        }
        anyhow::bail!("{name} must be an http://localhost:<port> origin in local dev");
    }
    Ok(origin)
}

fn validate_local_clerk_issuer(issuer: &str) -> anyhow::Result<()> {
    let issuer = issuer.trim_end_matches('/');
    if issuer.contains("clerk.scopevcs.com") || issuer.contains("scopevcs.com") {
        anyhow::bail!("{CLERK_ISSUER_ENV} must not point at production Clerk in local dev");
    }
    if !issuer.ends_with(".clerk.accounts.dev") {
        anyhow::bail!("{CLERK_ISSUER_ENV} must point at a Clerk development issuer");
    }
    Ok(())
}

fn configured_list_contains(values: &str, expected: &str) -> bool {
    values
        .split(',')
        .map(str::trim)
        .any(|value| value == expected)
}

fn dev_seed_user(snapshot: &DevEnvSnapshot) -> anyhow::Result<DevSeedUser> {
    let email = snapshot
        .dev_user_email
        .as_deref()
        .map(normalize_email)
        .filter(|email| email.contains('@'))
        .ok_or_else(|| {
            anyhow::anyhow!("{SCOPE_DEV_USER_EMAIL_ENV} must be set to your Clerk dev email")
        })?;
    let handle = match snapshot.dev_user_handle.as_deref() {
        Some(raw) => normalize_handle(raw).ok_or_else(|| {
            anyhow::anyhow!("{SCOPE_DEV_USER_HANDLE_ENV} must contain letters or numbers")
        })?,
        None => email
            .split('@')
            .next()
            .and_then(normalize_handle)
            .unwrap_or_else(|| "dev-user".to_string()),
    };

    Ok(DevSeedUser { email, handle })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{LOCAL_API_ORIGIN, LOCAL_APP_ORIGIN};

    #[test]
    fn only_the_configured_tailnet_api_origin_is_allowed_in_local_dev() {
        let api = "https://machine.example.ts.net:48090";
        let mut snapshot = DevEnvSnapshot {
            api_public_url: Some(api.into()),
            ..local_snapshot()
        };
        assert!(validate_snapshot(&snapshot).is_err());
        snapshot.tailnet_api_origin = Some(api.into());
        validate_snapshot(&snapshot).unwrap();

        let remote_app = DevEnvSnapshot {
            app_origin: Some(api.into()),
            clerk_authorized_parties: Some(api.into()),
            tailnet_api_origin: Some(api.into()),
            ..local_snapshot()
        };
        assert!(validate_snapshot(&remote_app).is_err());

        snapshot.api_public_url = Some("https://machine.example.ts.net:48100".into());
        assert!(validate_snapshot(&snapshot).is_err());
        for invalid in [
            "http://machine.example.ts.net:48090",
            "https://machine.example.ts.net.attacker.com",
            "https://machine.example.ts.net:48090/path",
        ] {
            snapshot.api_public_url = Some(invalid.into());
            snapshot.tailnet_api_origin = Some(invalid.into());
            assert!(validate_snapshot(&snapshot).is_err(), "{invalid}");
        }
    }

    #[test]
    fn local_runtime_rejects_unsafe_or_incomplete_settings() {
        for (mutate, expected) in [
            (
                (|snapshot: &mut DevEnvSnapshot| snapshot.database_url = None)
                    as fn(&mut DevEnvSnapshot),
                DATABASE_URL,
            ),
            (
                |snapshot| snapshot.railway_environment_name = Some("production".to_string()),
                "Railway environment variables",
            ),
            (
                |snapshot| snapshot.clerk_issuer = Some("https://clerk.scopevcs.com".to_string()),
                "production Clerk",
            ),
            (
                |snapshot| snapshot.dev_user_email = None,
                SCOPE_DEV_USER_EMAIL_ENV,
            ),
        ] {
            let mut snapshot = local_snapshot();
            mutate(&mut snapshot);
            let error = validate_snapshot(&snapshot).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn local_postgres_requires_localhost_and_scope_marker() {
        let validate_local_database_url = |database_url: &str| {
            validate_snapshot(&DevEnvSnapshot {
                database_url: Some(database_url.to_string()),
                ..local_snapshot()
            })
        };
        validate_local_database_url("postgres://scope:scope@127.0.0.1:5432/scope_dev").unwrap();
        assert!(
            validate_local_database_url(
                "postgres://scope:scope@localhost/postgres?search_path=scope_test",
            )
            .is_err()
        );

        let error = validate_local_database_url("postgres://scope:scope@db.example.com/scope_dev")
            .unwrap_err();
        assert!(error.to_string().contains("localhost"));

        let error =
            validate_local_database_url("postgres://scope:scope@localhost/postgres").unwrap_err();
        assert!(error.to_string().contains("local/dev database"));
    }

    fn local_snapshot() -> DevEnvSnapshot {
        DevEnvSnapshot {
            scope_env: Some(LOCAL_SCOPE_ENV.to_string()),
            app_origin: Some(LOCAL_APP_ORIGIN.to_string()),
            api_public_url: Some(LOCAL_API_ORIGIN.to_string()),
            clerk_issuer: Some("https://scope-dev.clerk.accounts.dev".to_string()),
            clerk_authorized_parties: Some(LOCAL_APP_ORIGIN.to_string()),
            database_url: Some("postgres://scope:scope@127.0.0.1:5432/scope_dev".to_string()),
            dev_user_email: Some("dev@example.com".to_string()),
            dev_user_handle: Some("dev".to_string()),
            ..DevEnvSnapshot::default()
        }
    }
}
