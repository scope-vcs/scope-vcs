use crate::error::CliError;
use scope_domain::policy::ScopePath;
use scope_vcs::{HashDomain, ObjectId, is_canonical_file_path};
use std::{
    collections::BTreeSet,
    path::{Component, Path, PathBuf},
};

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

const MAX_REPO_ID_BYTES: usize = 256;
const STORE_SLUG_BYTES: usize = 48;

pub(crate) fn validate_repo_id(repo_id: &str) -> anyhow::Result<()> {
    let valid = !repo_id.is_empty()
        && repo_id.len() <= MAX_REPO_ID_BYTES
        && !repo_id.chars().any(char::is_control)
        && repo_id
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..");
    if valid {
        Ok(())
    } else {
        Err(anyhow::anyhow!("Scope returned a malformed repository id"))
    }
}

pub(crate) fn store_origin(api_url: &str) -> anyhow::Result<String> {
    let parsed = reqwest::Url::parse(api_url.trim())
        .map_err(|error| anyhow::anyhow!("invalid Scope API URL {api_url}: {error}"))?;
    if !parsed.has_host() {
        anyhow::bail!("invalid Scope API URL {api_url}: missing host");
    }
    Ok(format!(
        "{}{}",
        parsed.origin().ascii_serialization(),
        parsed.path().trim_end_matches('/')
    ))
}

pub fn store_root(
    base: &Path,
    api_url: &str,
    repo_id: &str,
    incarnation_id: Option<&str>,
) -> anyhow::Result<PathBuf> {
    validate_repo_id(repo_id)?;
    let incarnation = match incarnation_id {
        Some(value) => {
            let valid = !value.is_empty()
                && value.len() <= MAX_REPO_ID_BYTES
                && !value
                    .bytes()
                    .any(|byte| byte == 0 || byte.is_ascii_control());
            if !valid {
                anyhow::bail!("Scope returned a malformed repository incarnation id");
            }
            value
        }
        None => "",
    };
    let origin = store_origin(api_url)?;
    let slug = repo_id
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
                character.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .take(STORE_SLUG_BYTES)
        .collect::<String>();
    let digest = ObjectId::hash_parts(
        HashDomain::Blob,
        &[
            b"scope-native-store\0",
            origin.as_bytes(),
            b"\0",
            repo_id.as_bytes(),
            b"\0",
            incarnation.as_bytes(),
        ],
    );
    Ok(base.join(format!("{slug}-{}", digest.to_hex())))
}

pub(crate) enum PreflightPath {
    Ready(PathBuf),
    BlockedByRemovedSymlink,
}

fn resolve_workspace_path(root: &Path, path: &ScopePath) -> anyhow::Result<PathBuf> {
    let lower = path.as_str().to_ascii_lowercase();
    let reserved_marker =
        lower == format!("/{MARKER_FILE}") || lower.starts_with(&format!("/{MARKER_FILE}/"));
    if !is_canonical_file_path(path) || reserved_marker {
        anyhow::bail!("{path} cannot be materialized in a native workspace");
    }
    let mut resolved = root.to_path_buf();
    for segment in path.as_str().trim_start_matches('/').split('/') {
        let unsafe_segment = segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.contains('\0')
            || (cfg!(windows) && (segment.contains('\\') || segment.contains(':')));
        if unsafe_segment {
            anyhow::bail!("{path} is not a safe local path");
        }
        resolved.push(segment);
    }
    Ok(resolved)
}

pub(crate) fn workspace_file(root: &Path, path: &ScopePath) -> anyhow::Result<PathBuf> {
    let resolved = resolve_workspace_path(root, path)?;
    reject_symlink_ancestors(root, path, &resolved, None)?;
    Ok(resolved)
}

pub(crate) fn preflight_workspace_file(
    root: &Path,
    path: &ScopePath,
    removable: &BTreeSet<&ScopePath>,
) -> anyhow::Result<PreflightPath> {
    let resolved = resolve_workspace_path(root, path)?;
    if reject_symlink_ancestors(root, path, &resolved, Some(removable))? {
        Ok(PreflightPath::BlockedByRemovedSymlink)
    } else {
        Ok(PreflightPath::Ready(resolved))
    }
}

fn reject_symlink_ancestors(
    root: &Path,
    path: &ScopePath,
    resolved: &Path,
    removable: Option<&BTreeSet<&ScopePath>>,
) -> anyhow::Result<bool> {
    let Some(parent) = resolved.parent() else {
        return Ok(false);
    };
    let Ok(relative) = parent.strip_prefix(root) else {
        anyhow::bail!("{path} is not a safe local path");
    };
    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component);
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                if removable.is_some_and(|allowed| {
                    scope_path(root, &current).is_some_and(|ancestor| allowed.contains(&ancestor))
                }) {
                    return Ok(true);
                }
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
                return Ok(false);
            }
            Err(error) => {
                return Err(
                    anyhow::Error::new(error).context(format!("inspect {}", current.display()))
                );
            }
        }
    }
    Ok(false)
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

#[cfg(test)]
mod tests {
    use super::{store_origin, store_root, validate_repo_id, workspace_file};
    use serde_json::json;
    use std::path::Path;

    fn smuggled(raw: &str) -> scope_domain::policy::ScopePath {
        serde_json::from_value(json!(raw)).unwrap()
    }

    #[test]
    fn workspace_file_rejects_noncanonical_paths() {
        let root = Path::new("/workspace");
        for raw in [
            "/../outside.txt",
            "relative.txt",
            "/a//b",
            "/a/./b",
            "/",
            "/a/",
        ] {
            assert!(workspace_file(root, &smuggled(raw)).is_err(), "{raw}");
        }
        assert_eq!(
            workspace_file(root, &smuggled("/src/app.ts")).unwrap(),
            root.join("src").join("app.ts")
        );
    }

    #[test]
    fn owner_name_repository_ids_get_distinct_filesystem_safe_stores() {
        let base = Path::new("/stores");
        let api = "https://scope.example";
        let owned = store_root(base, api, "adam/demo", Some("inc-1")).unwrap();
        let name = owned.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("adam_demo-"), "{name}");
        assert!(
            name.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "{name}"
        );
        assert_eq!(owned.parent(), Some(base));
        assert_eq!(
            owned,
            store_root(base, api, "adam/demo", Some("inc-1")).unwrap()
        );
        assert_ne!(
            owned,
            store_root(base, api, "adam/demo", Some("inc-2")).unwrap()
        );
        assert_ne!(owned, store_root(base, api, "adam/demo", None).unwrap());
        assert_ne!(
            owned,
            store_root(base, api, "adam_demo", Some("inc-1")).unwrap()
        );
        assert_ne!(
            owned,
            store_root(base, api, "Adam/demo", Some("inc-1")).unwrap()
        );
        for bad in [
            "",
            "/adam",
            "adam/",
            "adam//demo",
            "adam/../demo",
            "a\0b",
            "a\nb",
        ] {
            assert!(validate_repo_id(bad).is_err(), "{bad:?}");
        }
        assert!(validate_repo_id(&"a".repeat(257)).is_err());
    }

    #[test]
    fn same_repository_on_different_servers_gets_distinct_stores() {
        let base = Path::new("/stores");
        let first = store_root(base, "https://one.example", "adam/demo", Some("inc-1")).unwrap();
        let second = store_root(base, "https://two.example", "adam/demo", Some("inc-1")).unwrap();
        let other_port =
            store_root(base, "https://one.example:8443", "adam/demo", Some("inc-1")).unwrap();
        let plain = store_root(base, "http://one.example", "adam/demo", Some("inc-1")).unwrap();
        assert_ne!(first, second);
        assert_ne!(first, other_port);
        assert_ne!(first, plain);
        for equivalent in [
            "https://one.example/",
            "HTTPS://ONE.example",
            "https://One.Example:443/",
            " https://one.example ",
        ] {
            assert_eq!(
                store_root(base, equivalent, "adam/demo", Some("inc-1")).unwrap(),
                first,
                "{equivalent}"
            );
        }
        assert_eq!(
            store_origin("https://one.example/api/").unwrap(),
            "https://one.example/api"
        );
        assert_ne!(
            store_root(base, "https://one.example/api", "adam/demo", Some("inc-1")).unwrap(),
            first
        );
        assert!(store_root(base, "not a url", "adam/demo", Some("inc-1")).is_err());
    }
}
