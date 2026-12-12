use std::{
    ffi::OsStr,
    path::Path,
    process::{Command, Output},
};

pub(crate) fn run_git(cwd: &Path, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Output {
    let output = Command::new("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}
