use sqlx::postgres::PgConnectOptions;
use std::{ffi::OsString, fmt, net::IpAddr};

#[derive(Clone)]
pub struct LocalDevDatabase {
    pub(crate) options: PgConnectOptions,
    pub(crate) url: String,
}

impl fmt::Debug for LocalDevDatabase {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalDevDatabase")
            .field("host", &self.options.get_host())
            .field("database", &self.options.get_database())
            .finish_non_exhaustive()
    }
}

impl LocalDevDatabase {
    pub fn parse(raw: &str) -> anyhow::Result<Self> {
        Self::parse_with_pg_hostaddr(raw, std::env::var_os("PGHOSTADDR"))
    }

    fn parse_with_pg_hostaddr(raw: &str, pg_hostaddr: Option<OsString>) -> anyhow::Result<Self> {
        if pg_hostaddr.is_some() {
            anyhow::bail!("PGHOSTADDR must not redirect the local dev database");
        }
        let mut url = url::Url::parse(raw)
            .map_err(|_| anyhow::anyhow!("DATABASE_URL must be a PostgreSQL URL"))?;
        if !matches!(url.scheme(), "postgres" | "postgresql") || url.fragment().is_some() {
            anyhow::bail!("DATABASE_URL must be a PostgreSQL URL without a fragment");
        }
        if url.as_str().to_ascii_lowercase().contains("%00") {
            anyhow::bail!("DATABASE_URL must not contain NUL bytes");
        }
        if url.query_pairs().any(|(key, _)| {
            matches!(
                key.as_ref(),
                "search_path" | "schema" | "current_schema" | "currentSchema"
            )
        }) {
            anyhow::bail!(
                "DATABASE_URL schema aliases are unsupported; use a dedicated Scope local/dev database"
            );
        }
        if url.query_pairs().any(|(key, _)| {
            !matches!(
                key.as_ref(),
                "host"
                    | "port"
                    | "dbname"
                    | "user"
                    | "password"
                    | "sslmode"
                    | "ssl-mode"
                    | "sslrootcert"
                    | "ssl-root-cert"
                    | "ssl-ca"
                    | "sslcert"
                    | "ssl-cert"
                    | "sslkey"
                    | "ssl-key"
                    | "application_name"
                    | "statement-cache-capacity"
            )
        }) {
            anyhow::bail!("DATABASE_URL contains an unsupported local connection parameter");
        }

        let options: PgConnectOptions = url.as_str().parse()?;
        let host = options.get_host().trim_matches(['[', ']']);
        let loopback = host.eq_ignore_ascii_case("localhost")
            || host
                .parse::<IpAddr>()
                .is_ok_and(|address| address.is_loopback());
        if !loopback || options.get_socket().is_some() {
            anyhow::bail!("DATABASE_URL must target localhost over TCP in local dev");
        }
        let database = options.get_database().unwrap_or_default();
        if !is_local_database(database) {
            anyhow::bail!("DATABASE_URL must target a dedicated Scope local/dev database");
        }
        if options.get_options().is_some_and(|value| !value.is_empty()) {
            anyhow::bail!(
                "DATABASE_URL and PGOPTIONS must not override local seed options; local seeding uses the public schema"
            );
        }
        url.query_pairs_mut()
            .append_pair("options[search_path]", "public");
        Ok(Self {
            options: options.options([("search_path", "public")]),
            url: url.into(),
        })
    }

    pub fn into_url(self) -> String {
        self.url
    }
}

fn is_local_database(name: &str) -> bool {
    [
        "scope_dev",
        "scope-dev",
        "scope_local",
        "scope-local",
        "scope_vcs_dev",
        "scope-vcs-dev",
        "scope_vcs_local",
        "scope-vcs-local",
        "scope_test",
        "scope-test",
    ]
    .iter()
    .any(|prefix| {
        name == *prefix
            || name
                .strip_prefix(prefix)
                .is_some_and(|suffix| suffix.starts_with('_') || suffix.starts_with('-'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_target_overrides_cannot_escape_the_local_database() {
        for raw in [
            "postgres://localhost/scope_dev?host=db.example.net",
            "postgres://localhost/scope_dev?hostaddr=192.0.2.10",
            "postgres://localhost/scope_dev?application_name=x%00database%00customer_data",
            "postgres://scope%00database%00customer_data@localhost/scope_dev",
            "postgres://localhost/scope_dev?dbname=customer_data",
            "postgres://localhost/scope_dev?host=%2Ftmp",
            "postgres://localhost/customer_scope_dev",
            "postgres://127.0.0.1.example.com/scope_dev",
        ] {
            assert!(LocalDevDatabase::parse(raw).is_err(), "accepted {raw}");
        }
        assert!(
            LocalDevDatabase::parse_with_pg_hostaddr(
                "postgres://localhost/scope_dev",
                Some("192.0.2.10".into())
            )
            .is_err(),
            "accepted PGHOSTADDR"
        );
    }
}
