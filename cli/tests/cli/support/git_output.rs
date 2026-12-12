use super::git::run_git;
use std::{ffi::OsStr, path::Path, process::Output};

pub(crate) fn assert_success(output: &Output, action: &str) {
    assert!(
        output.status.success(),
        "{action} failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

pub(crate) fn git_stdout(cwd: &Path, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> String {
    String::from_utf8(run_git(cwd, args).stdout)
        .unwrap()
        .trim()
        .to_string()
}

pub(crate) fn commit_all(cwd: &Path, message: &str) -> String {
    run_git(cwd, ["add", "-A"]);
    run_git(
        cwd,
        [
            "-c",
            "user.name=Scope Test",
            "-c",
            "user.email=scope@example.test",
            "commit",
            "-qm",
            message,
        ],
    );
    git_stdout(cwd, ["rev-parse", "HEAD"])
}
