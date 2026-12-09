use crate::config::non_empty_env;

pub(crate) const SCOPE_GITHUB_APP_ID_ENV: &str = "SCOPE_GITHUB_APP_ID";
pub(crate) const SCOPE_GITHUB_APP_SLUG_ENV: &str = "SCOPE_GITHUB_APP_SLUG";
pub(crate) const SCOPE_GITHUB_APP_PRIVATE_KEY_ENV: &str = "SCOPE_GITHUB_APP_PRIVATE_KEY";
pub(crate) const SCOPE_GITHUB_APP_CLIENT_ID_ENV: &str = "SCOPE_GITHUB_APP_CLIENT_ID";
pub(crate) const SCOPE_GITHUB_APP_CLIENT_SECRET_ENV: &str = "SCOPE_GITHUB_APP_CLIENT_SECRET";
pub(crate) const SCOPE_GITHUB_WEBHOOK_SECRET_ENV: &str = "SCOPE_GITHUB_WEBHOOK_SECRET";

const GITHUB_APP_ENV: [&str; 6] = [
    SCOPE_GITHUB_APP_ID_ENV,
    SCOPE_GITHUB_APP_SLUG_ENV,
    SCOPE_GITHUB_APP_PRIVATE_KEY_ENV,
    SCOPE_GITHUB_APP_CLIENT_ID_ENV,
    SCOPE_GITHUB_APP_CLIENT_SECRET_ENV,
    SCOPE_GITHUB_WEBHOOK_SECRET_ENV,
];

#[derive(Clone)]
pub(crate) struct GitHubAppConfig {
    pub(crate) app_id: u64,
    pub(crate) slug: String,
    pub(crate) private_key: String,
    pub(crate) client_id: String,
    pub(crate) client_secret: String,
    pub(crate) webhook_secret: String,
}

impl GitHubAppConfig {
    pub(crate) fn from_env() -> anyhow::Result<Option<Self>> {
        Self::from_lookup(non_empty_env)
    }

    fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> anyhow::Result<Option<Self>> {
        let values = GITHUB_APP_ENV.map(|name| {
            lookup(name)
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        });
        let missing = GITHUB_APP_ENV
            .iter()
            .zip(&values)
            .filter(|(_, value)| value.is_none())
            .map(|(name, _)| *name)
            .collect::<Vec<_>>();
        if missing.len() == GITHUB_APP_ENV.len() {
            return Ok(None);
        }
        if !missing.is_empty() {
            anyhow::bail!(
                "the GitHub App is partly configured; set {} or unset every SCOPE_GITHUB_ variable",
                missing.join(", ")
            );
        }
        let [
            app_id,
            slug,
            private_key,
            client_id,
            client_secret,
            webhook_secret,
        ] = values.map(Option::unwrap_or_default);
        let app_id = app_id
            .parse::<u64>()
            .ok()
            .filter(|id| *id > 0)
            .ok_or_else(|| {
                anyhow::anyhow!("{SCOPE_GITHUB_APP_ID_ENV} must be a positive integer")
            })?;
        Ok(Some(Self {
            app_id,
            slug,
            private_key: pem_with_newlines(private_key),
            client_id,
            client_secret,
            webhook_secret,
        }))
    }
}

fn pem_with_newlines(value: String) -> String {
    if value.contains('\n') {
        value
    } else {
        value.replace("\\n", "\n")
    }
}
