use anyhow::Context;
use scope_vcs::FileMode;
use serde::{Serialize, de::DeserializeOwned};
use std::{
    ffi::OsStr,
    fs::{self, Metadata},
    io,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

pub(crate) fn temp_sibling(path: &Path) -> anyhow::Result<PathBuf> {
    let mut nonce = [0_u8; 8];
    getrandom::fill(&mut nonce).map_err(|error| anyhow::anyhow!("generate temp name: {error}"))?;
    Ok(path.with_file_name(format!(".scope-vcs-{}.tmp", hex::encode(nonce))))
}

pub(crate) fn is_temp_name(name: &OsStr) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix(".scope-")?.strip_suffix(".tmp"))
        .map(|name| name.strip_prefix("vcs-").unwrap_or(name))
        .is_some_and(|nonce| {
            nonce.len() == 16 && nonce.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    crate::atomic_file::write_atomic(path, bytes, false, |_| format!("write {}", path.display()))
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
    fallback_mode(metadata.file_type().is_symlink(), previous)
}

#[cfg_attr(all(unix, not(test)), expect(dead_code))]
fn fallback_mode(is_symlink: bool, previous: Option<FileMode>) -> FileMode {
    if is_symlink {
        FileMode::Symlink
    } else if let Some(mode @ (FileMode::Executable | FileMode::Symlink)) = previous {
        mode
    } else {
        FileMode::Regular
    }
}

pub(crate) fn read_content(path: &Path, mode: FileMode) -> anyhow::Result<Vec<u8>> {
    if mode == FileMode::Symlink {
        #[cfg(unix)]
        return read_link_target(path);
        #[cfg(not(unix))]
        return read_fallback_symlink(path);
    }
    fs::read(path).with_context(|| format!("read {}", path.display()))
}

#[cfg(unix)]
fn read_link_target(path: &Path) -> anyhow::Result<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    let target = fs::read_link(path).with_context(|| format!("read {}", path.display()))?;
    Ok(target.as_os_str().as_bytes().to_vec())
}

#[cfg(not(unix))]
fn read_link_target(path: &Path) -> anyhow::Result<Vec<u8>> {
    let target = fs::read_link(path).with_context(|| format!("read {}", path.display()))?;
    let target = target
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("symlink target {} is not valid UTF-8", path.display()))?;
    Ok(target.as_bytes().to_vec())
}

#[cfg_attr(all(unix, not(test)), expect(dead_code))]
fn read_fallback_symlink(path: &Path) -> anyhow::Result<Vec<u8>> {
    let metadata =
        fs::symlink_metadata(path).with_context(|| format!("inspect {}", path.display()))?;
    if metadata.file_type().is_symlink() {
        return read_link_target(path);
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
pub(crate) fn create_symlink(target: &[u8], link: &Path) -> io::Result<()> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    std::os::unix::fs::symlink(OsStr::from_bytes(target), link)
}

#[cfg(not(unix))]
pub(crate) fn create_symlink(target: &[u8], link: &Path) -> io::Result<()> {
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

#[cfg(test)]
mod tests {
    use super::{fallback_mode, read_content, read_fallback_symlink};
    use scope_vcs::FileMode;
    use std::fs;

    #[test]
    fn fallback_mode_keeps_cached_symlink_and_executable_modes() {
        assert_eq!(fallback_mode(true, None), FileMode::Symlink);
        assert_eq!(
            fallback_mode(true, Some(FileMode::Regular)),
            FileMode::Symlink
        );
        assert_eq!(
            fallback_mode(false, Some(FileMode::Symlink)),
            FileMode::Symlink
        );
        assert_eq!(
            fallback_mode(false, Some(FileMode::Executable)),
            FileMode::Executable
        );
        assert_eq!(
            fallback_mode(false, Some(FileMode::Regular)),
            FileMode::Regular
        );
        assert_eq!(fallback_mode(false, None), FileMode::Regular);
    }

    #[test]
    fn fallback_symlink_reads_plain_target_files_and_real_links() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("plain-link");
        fs::write(&plain, "../README.md").unwrap();
        assert_eq!(read_fallback_symlink(&plain).unwrap(), b"../README.md");
        assert!(read_fallback_symlink(&dir.path().join("missing")).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let real = dir.path().join("real-link");
            std::os::unix::fs::symlink("../README.md", &real).unwrap();
            assert_eq!(read_fallback_symlink(&real).unwrap(), b"../README.md");
            assert_eq!(
                read_content(&real, FileMode::Symlink).unwrap(),
                b"../README.md"
            );
            let raw = b"target-\xff.bin";
            let raw_link = dir.path().join("raw-link");
            super::create_symlink(raw, &raw_link).unwrap();
            assert_eq!(read_content(&raw_link, FileMode::Symlink).unwrap(), raw);
            assert_eq!(
                fs::read_link(&raw_link).unwrap().as_os_str().as_bytes(),
                raw
            );
        }
        assert_eq!(
            read_content(&plain, FileMode::Regular).unwrap(),
            b"../README.md"
        );
    }

    #[test]
    fn temp_sibling_stays_short_for_long_filenames() {
        let dir = tempfile::tempdir().unwrap();
        let long = dir.path().join("a".repeat(245));
        let sibling = super::temp_sibling(&long).unwrap();
        assert_eq!(sibling.parent(), long.parent());
        let name = sibling.file_name().unwrap().to_str().unwrap();
        assert!(name.len() <= 40, "{name}");
    }
}
