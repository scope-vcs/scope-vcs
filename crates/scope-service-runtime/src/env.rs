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
