use std::{env::VarError, fmt::Display, num::NonZeroUsize, str::FromStr};

#[cfg(feature = "postgres")]
use scope_postgres::db::{DEFAULT_METADATA_POOL_MAX_CONNECTIONS, MetadataPoolConfig};

pub const DATABASE_URL: &str = "DATABASE_URL";
pub const SCOPE_DIRECT_DATABASE_URL: &str = "SCOPE_DIRECT_DATABASE_URL";
pub const SCOPE_DATABASE_MAX_CONNECTIONS: &str = "SCOPE_DATABASE_MAX_CONNECTIONS";
pub const SCOPE_DATABASE_STATEMENT_CACHE_CAPACITY: &str = "SCOPE_DATABASE_STATEMENT_CACHE_CAPACITY";
const MAX_DATABASE_CONNECTIONS: u32 = 512;
const MAX_STATEMENT_CACHE_CAPACITY: usize = 10_000;

pub fn var(name: &str) -> anyhow::Result<Option<String>> {
    present(name, std::env::var(name))
}

fn present(name: &str, value: Result<String, VarError>) -> anyhow::Result<Option<String>> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(VarError::NotPresent) => Ok(None),
        Err(VarError::NotUnicode(_)) => anyhow::bail!("{name} must be valid Unicode"),
    }
}

pub fn non_blank(
    env: impl Fn(&str) -> anyhow::Result<Option<String>>,
    name: &str,
) -> anyhow::Result<Option<String>> {
    Ok(env(name)?.filter(|value| !value.trim().is_empty()))
}

pub fn parse<T>(
    env: impl Fn(&str) -> anyhow::Result<Option<String>>,
    name: &str,
) -> anyhow::Result<Option<T>>
where
    T: FromStr,
    T::Err: Display,
{
    non_blank(env, name)?
        .map(|value| {
            value
                .trim()
                .parse()
                .map_err(|error| anyhow::anyhow!("{name} is invalid: {error}"))
        })
        .transpose()
}

pub fn positive_usize(
    env: impl Fn(&str) -> anyhow::Result<Option<String>>,
    name: &str,
    default: usize,
) -> anyhow::Result<usize> {
    Ok(parse(env, name)?.map_or(default, NonZeroUsize::get))
}

pub fn bounded_positive<T>(
    env: impl Fn(&str) -> anyhow::Result<Option<String>>,
    name: &str,
    max: T,
) -> anyhow::Result<Option<T>>
where
    T: FromStr + PartialOrd + Display + From<u8>,
    T::Err: Display,
{
    match parse::<T>(env, name)? {
        Some(value) if value < T::from(1) || value > max => {
            anyhow::bail!("{name} is invalid: must be from 1 to {max}")
        }
        value => Ok(value),
    }
}

#[cfg(feature = "postgres")]
pub fn metadata_pool_config(
    env: impl Fn(&str) -> anyhow::Result<Option<String>>,
) -> anyhow::Result<MetadataPoolConfig> {
    Ok(MetadataPoolConfig {
        database_url: non_blank(&env, DATABASE_URL)?.ok_or_else(|| {
            anyhow::anyhow!("{DATABASE_URL} is required for Scope metadata storage")
        })?,
        direct_database_url: non_blank(&env, SCOPE_DIRECT_DATABASE_URL)?,
        max_connections: bounded_positive(
            &env,
            SCOPE_DATABASE_MAX_CONNECTIONS,
            MAX_DATABASE_CONNECTIONS,
        )?
        .unwrap_or(DEFAULT_METADATA_POOL_MAX_CONNECTIONS),
        statement_cache_capacity: bounded_positive(
            &env,
            SCOPE_DATABASE_STATEMENT_CACHE_CAPACITY,
            MAX_STATEMENT_CACHE_CAPACITY,
        )?,
    })
}

#[cfg(any(test, feature = "test-support"))]
pub fn fixed<'a>(
    pairs: &'a [(&'a str, &'a str)],
) -> impl Fn(&str) -> anyhow::Result<Option<String>> + 'a {
    move |name| {
        Ok(pairs
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| (*value).to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn non_unicode_values_name_the_variable() {
        let error = present("SCOPE_X", Err(VarError::NotUnicode(OsString::from("x")))).unwrap_err();
        assert_eq!(error.to_string(), "SCOPE_X must be valid Unicode");
        assert_eq!(present("SCOPE_X", Err(VarError::NotPresent)).unwrap(), None);
    }

    #[test]
    fn positive_values_trim_default_when_blank_and_reject_zero() {
        assert_eq!(positive_usize(fixed(&[]), "N", 7).unwrap(), 7);
        assert_eq!(positive_usize(fixed(&[("N", " \t")]), "N", 7).unwrap(), 7);
        assert_eq!(positive_usize(fixed(&[("N", " 12 ")]), "N", 7).unwrap(), 12);
        for invalid in ["0", "-1", "many", "1.5"] {
            let error = positive_usize(fixed(&[("N", invalid)]), "N", 7).unwrap_err();
            assert!(error.to_string().starts_with("N is invalid"), "{error}");
        }
        let error = positive_usize(
            |name: &str| present(name, Err(VarError::NotUnicode(OsString::new()))),
            "N",
            7,
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "N must be valid Unicode");
    }

    #[test]
    fn bounded_positive_values_reject_zero_and_values_above_the_ceiling() {
        assert_eq!(bounded_positive(fixed(&[]), "N", 8_u16).unwrap(), None);
        assert_eq!(
            bounded_positive(fixed(&[("N", " 8 ")]), "N", 8_u16).unwrap(),
            Some(8)
        );
        assert_eq!(
            bounded_positive(fixed(&[("N", "1")]), "N", 8_usize).unwrap(),
            Some(1)
        );
        for invalid in ["0", "9", "-1", "70000", "many"] {
            let error = bounded_positive(fixed(&[("N", invalid)]), "N", 8_u16).unwrap_err();
            assert!(error.to_string().starts_with("N is invalid"), "{error}");
        }
    }

    #[cfg(feature = "postgres")]
    #[test]
    fn metadata_pool_config_separates_pooled_and_direct_connections() {
        let direct = metadata_pool_config(fixed(&[(DATABASE_URL, "postgres://primary")])).unwrap();
        assert_eq!(direct.database_url, "postgres://primary");
        assert_eq!(direct.direct_database_url, None);
        assert_eq!(
            direct.max_connections,
            DEFAULT_METADATA_POOL_MAX_CONNECTIONS
        );
        assert_eq!(direct.statement_cache_capacity, None);

        let pooled = metadata_pool_config(fixed(&[
            (DATABASE_URL, "postgres://pgbouncer"),
            (SCOPE_DIRECT_DATABASE_URL, "postgres://primary"),
            (SCOPE_DATABASE_MAX_CONNECTIONS, " 10 "),
            (SCOPE_DATABASE_STATEMENT_CACHE_CAPACITY, " 64 "),
        ]))
        .unwrap();
        assert_eq!(pooled.database_url, "postgres://pgbouncer");
        assert_eq!(
            pooled.direct_database_url.as_deref(),
            Some("postgres://primary")
        );
        assert_eq!(pooled.max_connections, 10);
        assert_eq!(pooled.statement_cache_capacity, Some(64));

        for (invalid, name) in [
            (&[(DATABASE_URL, " ")][..], DATABASE_URL),
            (
                &[
                    (DATABASE_URL, "postgres://primary"),
                    (SCOPE_DATABASE_MAX_CONNECTIONS, "0"),
                ][..],
                SCOPE_DATABASE_MAX_CONNECTIONS,
            ),
            (
                &[
                    (DATABASE_URL, "postgres://primary"),
                    (SCOPE_DATABASE_MAX_CONNECTIONS, "4294967296"),
                ][..],
                SCOPE_DATABASE_MAX_CONNECTIONS,
            ),
            (
                &[
                    (DATABASE_URL, "postgres://primary"),
                    (SCOPE_DATABASE_MAX_CONNECTIONS, "513"),
                ][..],
                SCOPE_DATABASE_MAX_CONNECTIONS,
            ),
            (
                &[
                    (DATABASE_URL, "postgres://primary"),
                    (SCOPE_DATABASE_STATEMENT_CACHE_CAPACITY, "10001"),
                ][..],
                SCOPE_DATABASE_STATEMENT_CACHE_CAPACITY,
            ),
            (
                &[
                    (DATABASE_URL, "postgres://primary"),
                    (SCOPE_DATABASE_STATEMENT_CACHE_CAPACITY, "off"),
                ][..],
                SCOPE_DATABASE_STATEMENT_CACHE_CAPACITY,
            ),
            (
                &[
                    (DATABASE_URL, "postgres://pgbouncer"),
                    (SCOPE_DIRECT_DATABASE_URL, "postgres://primary"),
                    (SCOPE_DATABASE_STATEMENT_CACHE_CAPACITY, "0"),
                ][..],
                SCOPE_DATABASE_STATEMENT_CACHE_CAPACITY,
            ),
        ] {
            let error = metadata_pool_config(fixed(invalid)).err().unwrap();
            assert!(error.to_string().contains(name), "{error}");
        }
    }
}
