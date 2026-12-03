use scope_media_storage::MediaStorageSettings;
use scope_postgres::db::MetadataPoolConfig;
use scope_service_runtime::{env, http::ServiceEndpoint};
use scope_storage::config::required_env as required;

const MEDIA_GRANT_PUBLIC_KEY: &str = "SCOPE_MEDIA_GRANT_PUBLIC_KEY";
const MEDIA_ALLOWED_ORIGIN: &str = "SCOPE_MEDIA_ALLOWED_ORIGIN";
const MAX_STORAGE_OPERATIONS: &str = "SCOPE_MEDIA_MAX_STORAGE_OPERATIONS";
const MAX_CONCURRENT_UPLOADS: &str = "SCOPE_MEDIA_MAX_CONCURRENT_UPLOADS";
const MAX_CONCURRENT_READS: &str = "SCOPE_MEDIA_MAX_CONCURRENT_READS";

pub struct Settings {
    pub(crate) metadata_pool: MetadataPoolConfig,
    pub(crate) storage: MediaStorageSettings,
    pub(crate) grant_public_key_pem: String,
    pub(crate) concurrency: Concurrency,
    pub(crate) allowed_origin: String,
}

impl Settings {
    pub fn from_env() -> anyhow::Result<Self> {
        let storage = MediaStorageSettings::from_env()?;
        let allowed_origin = validate_origin(required(MEDIA_ALLOWED_ORIGIN)?)?;
        Ok(Self {
            metadata_pool: env::metadata_pool_config(env::var)?,
            storage,
            grant_public_key_pem: required(MEDIA_GRANT_PUBLIC_KEY)?,
            concurrency: Concurrency::from_env(env::var)?,
            allowed_origin,
        })
    }

    pub fn allowed_origin(&self) -> &str {
        &self.allowed_origin
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Concurrency {
    pub(crate) storage_operations: usize,
    pub(crate) uploads: usize,
    pub(crate) reads: usize,
}

impl Concurrency {
    fn from_env(env: impl Fn(&str) -> anyhow::Result<Option<String>>) -> anyhow::Result<Self> {
        Ok(Self {
            storage_operations: env::bounded_positive(&env, MAX_STORAGE_OPERATIONS, 1024)?
                .unwrap_or(32),
            uploads: env::bounded_positive(&env, MAX_CONCURRENT_UPLOADS, 512)?.unwrap_or(16),
            reads: env::bounded_positive(&env, MAX_CONCURRENT_READS, 1024)?.unwrap_or(64),
        })
    }
}

const HTTP_LOOPBACK_ORIGINS: [&str; 3] = ["http://localhost", "http://127.0.0.1", "http://[::1]"];

fn validate_origin(origin: String) -> anyhow::Result<String> {
    let exact =
        ServiceEndpoint::parse_origin(&origin).is_ok_and(|endpoint| endpoint.as_str() == origin);
    let strict_loopback = !origin.starts_with("http:")
        || HTTP_LOOPBACK_ORIGINS.iter().any(|loopback| {
            origin
                .strip_prefix(loopback)
                .is_some_and(|port| port.is_empty() || port.starts_with(':'))
        });
    if !(exact && strict_loopback) {
        anyhow::bail!(
            "{MEDIA_ALLOWED_ORIGIN} must be an exact HTTPS origin, or an HTTP loopback origin"
        )
    }
    Ok(origin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrency_defaults_scale_and_rejects_values_outside_bounds() {
        assert_eq!(
            Concurrency::from_env(env::fixed(&[])).unwrap(),
            Concurrency {
                storage_operations: 32,
                uploads: 16,
                reads: 64,
            }
        );
        assert_eq!(
            Concurrency::from_env(env::fixed(&[
                (MAX_STORAGE_OPERATIONS, " 128 "),
                (MAX_CONCURRENT_UPLOADS, "40"),
                (MAX_CONCURRENT_READS, "256\n"),
            ]))
            .unwrap(),
            Concurrency {
                storage_operations: 128,
                uploads: 40,
                reads: 256,
            }
        );
        assert_eq!(
            Concurrency::from_env(env::fixed(&[
                (MAX_STORAGE_OPERATIONS, "1024"),
                (MAX_CONCURRENT_UPLOADS, "512"),
                (MAX_CONCURRENT_READS, "1024"),
            ]))
            .unwrap(),
            Concurrency {
                storage_operations: 1024,
                uploads: 512,
                reads: 1024,
            }
        );
        for (name, above_max) in [
            (MAX_STORAGE_OPERATIONS, "1025"),
            (MAX_CONCURRENT_UPLOADS, "513"),
            (MAX_CONCURRENT_READS, "1025"),
        ] {
            for invalid in ["0", "-4", "lots", above_max] {
                let error = Concurrency::from_env(env::fixed(&[(name, invalid)])).unwrap_err();
                assert!(error.to_string().contains(name), "{error}");
            }
        }
    }

    #[test]
    fn browser_origin_has_no_trailing_slash_or_insecure_remote_scheme() {
        assert_eq!(
            validate_origin("https://scopevcs.com".to_string()).unwrap(),
            "https://scopevcs.com"
        );
        assert!(validate_origin("https://scopevcs.com/".to_string()).is_err());
        assert!(validate_origin("http://scopevcs.com".to_string()).is_err());
        assert!(validate_origin("http://localhost:3000".to_string()).is_ok());
        assert!(validate_origin("http://127.0.0.1:3000".to_string()).is_ok());
        assert!(validate_origin("http://[::1]:3000".to_string()).is_ok());
        assert!(validate_origin("http://localhost.attacker:3000".to_string()).is_err());
        assert!(validate_origin("http://127.0.0.2:3000".to_string()).is_err());
        assert!(validate_origin("https://scopevcs.com:443".to_string()).is_err());
        assert!(validate_origin("https://scopevcs.com/path".to_string()).is_err());
    }
}
