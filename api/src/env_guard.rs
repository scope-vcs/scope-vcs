macro_rules! env_snapshot {
    ($name:ident { $($field:ident: $env:expr),* $(,)? }) => {
        #[derive(Default)]
        struct $name {
            $($field: Option<String>,)*
        }

        impl $name {
            fn from_env() -> Self {
                Self {
                    $($field: crate::config::non_empty_env($env),)*
                }
            }
        }
    };
}
pub(crate) use env_snapshot;

pub(crate) fn required<'a>(name: &str, value: &'a Option<String>) -> anyhow::Result<&'a str> {
    value
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("{name} is required"))
}

pub(crate) fn require_exact(
    name: &str,
    actual: Option<&str>,
    expected: &str,
) -> anyhow::Result<()> {
    match actual {
        Some(actual) if actual == expected => Ok(()),
        Some(_) => anyhow::bail!("{name} must be {expected}"),
        None => anyhow::bail!("{name} is required"),
    }
}
