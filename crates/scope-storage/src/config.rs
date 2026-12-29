use crate::{S3Settings, objects::ObjectStoreError, s3::READ_SILENCE_LIMIT};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};

impl S3Settings {
    pub fn new(
        endpoint: String,
        bucket: String,
        region: String,
        access_key_id: String,
        secret_access_key: String,
    ) -> Self {
        Self {
            endpoint,
            bucket,
            region,
            access_key_id,
            secret_access_key,
            force_path_style: false,
            read_silence_limit: READ_SILENCE_LIMIT,
        }
    }

    pub fn from_env(prefix: &str) -> Result<Self, ObjectStoreError> {
        Self::from_lookup(prefix, |name| std::env::var(name).ok())
    }

    pub fn from_lookup(
        prefix: &str,
        get: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, ObjectStoreError> {
        let optional = |suffix: &str| {
            get(&format!("{prefix}_{suffix}")).filter(|value| !value.trim().is_empty())
        };
        let read = |suffix| {
            optional(suffix).ok_or_else(|| {
                ObjectStoreError::internal_message(format!("{prefix}_{suffix} is required"))
            })
        };
        let endpoint = read("ENDPOINT")?;
        validate_endpoint(&endpoint)?;
        let mut settings = Self::new(
            endpoint,
            read("NAME")?,
            read("REGION")?,
            read("ACCESS_KEY_ID")?,
            read("SECRET_ACCESS_KEY")?,
        );
        settings.force_path_style = optional("FORCE_PATH_STYLE").is_some_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes"
            )
        });
        Ok(settings)
    }
}

fn validate_endpoint(value: &str) -> Result<(), ObjectStoreError> {
    let url = url::Url::parse(value).map_err(ObjectStoreError::internal)?;
    let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if !(url.scheme() == "https" || (url.scheme() == "http" && loopback))
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(ObjectStoreError::internal_message(
            "object storage endpoint must be an HTTPS origin or an HTTP loopback origin",
        ));
    }
    Ok(())
}

pub fn encryption_key_from_env(name: &str) -> Result<[u8; 32], ObjectStoreError> {
    encryption_key_from_lookup(name, |name| std::env::var(name).ok())
}

pub fn encryption_key_from_lookup(
    name: &str,
    get: impl Fn(&str) -> Option<String>,
) -> Result<[u8; 32], ObjectStoreError> {
    let encoded = get(name)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ObjectStoreError::internal_message(format!("{name} is required")))?;
    decode_encryption_key(name, &encoded)
}

fn decode_encryption_key(name: &str, encoded: &str) -> Result<[u8; 32], ObjectStoreError> {
    let decoded = BASE64.decode(encoded.trim()).map_err(|error| {
        ObjectStoreError::internal_message(format!("{name} must be base64: {error}"))
    })?;
    decoded.try_into().map_err(|_| {
        ObjectStoreError::internal_message(format!("{name} must decode to exactly 32 bytes"))
    })
}
