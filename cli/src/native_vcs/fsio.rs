use anyhow::Context;
use scope_vcs::FileMode;
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs::{self, File, Metadata},
    io::{self, Write},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

pub(crate) fn temp_sibling(path: &Path) -> anyhow::Result<PathBuf> {
    let mut nonce = [0_u8; 8];
    getrandom::fill(&mut nonce).map_err(|error| anyhow::anyhow!("generate temp name: {error}"))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    Ok(path.with_file_name(format!(".{name}.{}.tmp", hex::encode(nonce))))
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let temp = temp_sibling(path)?;
    let written = File::create(&temp)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&temp, path));
    if written.is_err() {
        fs::remove_file(&temp).ok();
    }
    written.with_context(|| format!("write {}", path.display()))
}

pub(crate) fn write_json<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec_pretty(value).context("serialize native VCS state")?;
    write_atomic(path, &bytes)
}

pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> anyhow::Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .with_context(|| format!("parse {}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

pub(crate) fn mtime_nanos(metadata: &Metadata) -> u64 {
    metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .and_then(|elapsed| u64::try_from(elapsed.as_nanos()).ok())
        .unwrap_or(0)
}

#[cfg(unix)]
pub(crate) fn detect_mode(metadata: &Metadata, _previous: Option<FileMode>) -> FileMode {
    use std::os::unix::fs::PermissionsExt;
    if metadata.file_type().is_symlink() {
        FileMode::Symlink
    } else if metadata.permissions().mode() & 0o111 != 0 {
        FileMode::Executable
    } else {
        FileMode::Regular
    }
}

#[cfg(not(unix))]
pub(crate) fn detect_mode(metadata: &Metadata, previous: Option<FileMode>) -> FileMode {
    if metadata.file_type().is_symlink() {
        FileMode::Symlink
    } else if previous == Some(FileMode::Executable) {
        FileMode::Executable
    } else {
        FileMode::Regular
    }
}

pub(crate) fn read_content(path: &Path, mode: FileMode) -> anyhow::Result<Vec<u8>> {
    if mode == FileMode::Symlink {
        let target = fs::read_link(path).with_context(|| format!("read {}", path.display()))?;
        return Ok(target.to_string_lossy().into_owned().into_bytes());
    }
    fs::read(path).with_context(|| format!("read {}", path.display()))
}

#[cfg(unix)]
pub(crate) fn set_mode(path: &Path, mode: FileMode) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let bits = match mode {
        FileMode::Executable => 0o755,
        FileMode::Regular | FileMode::Symlink => 0o644,
    };
    fs::set_permissions(path, fs::Permissions::from_mode(bits))
}

#[cfg(not(unix))]
pub(crate) fn set_mode(path: &Path, _mode: FileMode) -> io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_readonly(false);
    fs::set_permissions(path, permissions)
}

#[cfg(unix)]
pub(crate) fn seal_read_only(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o444))
}

#[cfg(not(unix))]
pub(crate) fn seal_read_only(path: &Path) -> io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_readonly(true);
    fs::set_permissions(path, permissions)
}

#[cfg(unix)]
pub(crate) fn create_symlink(target: &str, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
pub(crate) fn create_symlink(target: &str, link: &Path) -> io::Result<()> {
    fs::write(link, target)
}

pub(crate) fn ensure_empty_dir(path: &Path) -> anyhow::Result<()> {
    match fs::read_dir(path) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Err(crate::error::CliError::usage(format!(
                    "{} already exists and is not empty",
                    path.display()
                ))
                .into());
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(path).with_context(|| format!("create {}", path.display()))
        }
        Err(error) => Err(error).with_context(|| format!("inspect {}", path.display())),
    }
}
