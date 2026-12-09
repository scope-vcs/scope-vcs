use std::{
    path::Path,
    process::{Command, Output},
};

pub(crate) fn assert_success(output: &Output, action: &str) {
    assert!(
        output.status.success(),
        "{action} failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

pub(crate) fn git_stdout(
    cwd: &Path,
    args: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>,
) -> String {
    let output = Command::new("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap();
    assert_success(&output, "inspect Git checkout");
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

pub(crate) fn commit_all(cwd: &Path, message: &str) -> String {
    super::git::run_git(cwd, ["add", "-A"]);
    super::git::run_git(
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
    String::from_utf8(super::git::run_git(cwd, ["rev-parse", "HEAD"]).stdout)
        .unwrap()
        .trim()
        .to_owned()
}
