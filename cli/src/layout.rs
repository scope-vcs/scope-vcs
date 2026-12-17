use crate::{display::terminal_text, error::CliError};
use std::{fs, io::Read, path::Path};

pub(crate) fn preview_url(api_url: &str, path: &[&str], query: &str) -> anyhow::Result<String> {
    let origin = std::env::var("SCOPE_APP_ORIGIN")
        .or_else(|_| std::env::var("SCOPE_DEV_TAILNET_WEB_ORIGIN"))
        .unwrap_or_else(|_| match api_url {
            crate::api::DEFAULT_API_URL => "https://scopevcs.com".to_owned(),
            other => other.to_owned(),
        });
    crate::context::validate_api_url(&origin)?;
    let mut url = reqwest::Url::parse(&origin)?;
    url.path_segments_mut()
        .map_err(|_| CliError::usage("Invalid SCOPE_APP_ORIGIN"))?
        .clear()
        .extend(path);
    url.set_query(Some(query));
    Ok(url.into())
}

pub(crate) fn read_text(path: &Path, limit: usize) -> anyhow::Result<String> {
    let label = terminal_text(&path.display().to_string());
    let failed = |error| CliError::usage(format!("Cannot read {label}: {error}"));
    if !fs::symlink_metadata(path).map_err(failed)?.is_file() {
        return Err(CliError::usage(format!("{label} must be a regular file, not a link")).into());
    }
    let mut options = fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut bytes = Vec::new();
    options
        .open(path)
        .map_err(failed)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() > limit {
        return Err(CliError::payload_too_large(format!(
            "{label} exceeds the remaining {limit} bytes"
        ))
        .into());
    }
    String::from_utf8(bytes).map_err(|_| CliError::usage(format!("{label} must be UTF-8")).into())
}
