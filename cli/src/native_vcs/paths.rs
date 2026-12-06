use crate::error::CliError;
use scope_domain::policy::ScopePath;
use std::path::{Component, Path, PathBuf};

pub const STORE_HOME_ENV: &str = "SCOPE_VCS_HOME";
pub const MARKER_FILE: &str = ".scope-workspace.json";

pub fn store_base() -> anyhow::Result<PathBuf> {
    if let Some(home) = non_empty_env(STORE_HOME_ENV) {
        return Ok(PathBuf::from(home));
    }
    if let Some(data) = non_empty_env("XDG_DATA_HOME") {
        return Ok(PathBuf::from(data).join("scope").join("repos"));
    }
    if cfg!(windows)
        && let Some(local) = non_empty_env("LOCALAPPDATA")
    {
        return Ok(PathBuf::from(local).join("scope").join("repos"));
    }
    let home = non_empty_env("HOME").ok_or_else(|| {
        CliError::usage(format!(
            "cannot locate a data directory for native workspaces; set {STORE_HOME_ENV}"
        ))
    })?;
    Ok(PathBuf::from(home)
        .join(".local")
        .join("share")
        .join("scope")
        .join("repos"))
}

fn non_empty_env(key: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(key).filter(|value| !value.is_empty())
}

pub(crate) fn validate_repo_id(repo_id: &str) -> anyhow::Result<()> {
    let valid = !repo_id.is_empty()
        && repo_id.len() <= 128
        && repo_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    if valid {
        Ok(())
    } else {
        Err(anyhow::anyhow!("Scope returned a malformed repository id"))
    }
}

pub(crate) fn workspace_file(root: &Path, path: &ScopePath) -> anyhow::Result<PathBuf> {
    if path == &ScopePath::root() || path.as_str() == format!("/{MARKER_FILE}") {
        anyhow::bail!("{path} cannot be materialized in a native workspace");
    }
    let mut resolved = root.to_path_buf();
    for segment in path.as_str().trim_start_matches('/').split('/') {
        let unsafe_segment = segment.contains('\0')
            || (cfg!(windows) && (segment.contains('\\') || segment.contains(':')));
        if unsafe_segment {
            anyhow::bail!("{path} is not a safe local path");
        }
        resolved.push(segment);
    }
    reject_symlink_ancestors(root, path, &resolved)?;
    Ok(resolved)
}

pub(crate) fn reject_symlink_ancestors(
    root: &Path,
    path: &ScopePath,
    resolved: &Path,
) -> anyhow::Result<()> {
    let Some(parent) = resolved.parent() else {
        return Ok(());
    };
    let Ok(relative) = parent.strip_prefix(root) else {
        anyhow::bail!("{path} is not a safe local path");
    };
    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component);
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(CliError::conflict(format!(
                    "{path} is below the symbolic link {}; remove the link and retry",
                    current.display()
                ))
                .into());
            }
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(());
            }
            Err(error) => {
                return Err(
                    anyhow::Error::new(error).context(format!("inspect {}", current.display()))
                );
            }
        }
    }
    Ok(())
}

pub(crate) fn scope_path(root: &Path, file: &Path) -> Option<ScopePath> {
    let relative = file.strip_prefix(root).ok()?;
    let mut raw = String::new();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return None;
        };
        raw.push('/');
        raw.push_str(part.to_str()?);
    }
    ScopePath::parse(raw).ok()
}

pub(crate) fn analyzer_path(raw: &str) -> Option<ScopePath> {
    ScopePath::parse(format!("/{}", raw.trim_start_matches('/'))).ok()
}

pub(crate) fn absolute(path: &Path) -> anyhow::Result<PathBuf> {
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    Ok(std::env::current_dir()?.join(path))
}
