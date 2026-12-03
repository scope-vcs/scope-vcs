use crate::config::SCOPE_RUNTIME_ROLE_ENV;
use scope_service_runtime::env;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RuntimeRole {
    #[default]
    All,
    Api,
    Worker,
}

impl RuntimeRole {
    pub fn from_env() -> anyhow::Result<Self> {
        Self::parse(env::var(SCOPE_RUNTIME_ROLE_ENV)?.as_deref())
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

#[cfg(test)]
mod tests {
    use super::RuntimeRole;

    #[test]
    fn runtime_role_defaults_to_all_and_rejects_unknown_roles() {
        for (value, role) in [
            (None, RuntimeRole::All),
            (Some(" "), RuntimeRole::All),
            (Some("ALL"), RuntimeRole::All),
            (Some("Api"), RuntimeRole::Api),
            (Some("worker"), RuntimeRole::Worker),
        ] {
            assert_eq!(RuntimeRole::parse(value).unwrap(), role);
        }
        let error = RuntimeRole::parse(Some("scheduler")).unwrap_err();
        assert!(error.to_string().contains("SCOPE_RUNTIME_ROLE"));
    }
}
