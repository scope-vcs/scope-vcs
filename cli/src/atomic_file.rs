use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
pub(crate) enum WriteStep {
    Create,
    Write,
    Sync,
    Replace,
}

fn create_temp(parent: &Path, owner_only: bool) -> io::Result<(PathBuf, fs::File)> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if owner_only {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = owner_only;

    for _ in 0..16 {
        let mut nonce = [0_u8; 8];
        getrandom::fill(&mut nonce).map_err(|error| io::Error::other(error.to_string()))?;
        let candidate = parent.join(format!(".scope-{}.tmp", hex::encode(nonce)));
        match options.open(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to allocate unique temporary file",
    ))
}

pub(crate) fn write_atomic(
    path: &Path,
    bytes: &[u8],
    owner_only: bool,
    context: impl Fn(WriteStep) -> String,
) -> anyhow::Result<()> {
    let context = &context;
    let fail = |step: WriteStep| move |error| anyhow::Error::new(error).context(context(step));
    let parent = path.parent().unwrap_or(Path::new("."));
    let (temp_path, mut file) = create_temp(parent, owner_only).map_err(fail(WriteStep::Create))?;
    let result = (|| {
        file.write_all(bytes).map_err(fail(WriteStep::Write))?;
        file.sync_all().map_err(fail(WriteStep::Sync))?;
        drop(file);
        fs::rename(&temp_path, path).map_err(fail(WriteStep::Replace))
    })();
    if result.is_err() {
        fs::remove_file(&temp_path).ok();
    }
    result
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn replacements_keep_requested_modes_and_clean_up_failed_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let mode = |name: &str| {
            fs::metadata(dir.path().join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        fs::write(dir.path().join("secret"), "old").unwrap();
        fs::set_permissions(dir.path().join("secret"), fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(dir.path().join("reference"), "").unwrap();
        fs::create_dir_all(dir.path().join("occupied/child")).unwrap();

        write_atomic(&dir.path().join("secret"), b"new", true, |_| String::new()).unwrap();
        write_atomic(&dir.path().join("shared"), b"shared", false, |_| {
            String::new()
        })
        .unwrap();
        let error = write_atomic(&dir.path().join("occupied"), b"x", true, |step| {
            matches!(step, WriteStep::Replace).to_string()
        })
        .unwrap_err();
        let missing_dir = dir.path().join("missing");
        let missing_error = write_atomic(&missing_dir.join("file"), b"x", true, |step| {
            if matches!(step, WriteStep::Create) {
                "create file".to_string()
            } else {
                String::new()
            }
        })
        .unwrap_err();
        let expected_os_error = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(missing_dir.join("probe"))
            .unwrap_err();

        assert_eq!(fs::read(dir.path().join("secret")).unwrap(), b"new");
        assert_eq!(mode("secret"), 0o600);
        assert_eq!(mode("shared"), mode("reference"));
        assert_eq!(error.to_string(), "true");
        assert_eq!(
            format!("{missing_error:#}"),
            format!("create file: {expected_os_error}")
        );
        let mut names = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        names.sort();
        assert_eq!(names, ["occupied", "reference", "secret", "shared"]);
    }
}
