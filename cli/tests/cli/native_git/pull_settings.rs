use super::fake::Native;
use crate::support::*;
use std::{fs, path::Path};

fn settings(work: &Path) -> Vec<String> {
    let mut settings = git_stdout(work, ["config", "--local", "--list"])
        .lines()
        .map(str::to_string)
        .collect::<Vec<_>>();
    settings.sort();
    settings
}

#[test]
fn a_pull_writes_no_settings_when_they_are_right() {
    let native = Native::start();
    let work = native.checkout("work");
    native.scope(&work, ["pull"]);
    let right = settings(&work);

    fs::write(work.join(".git/config.lock"), "").unwrap();
    native.scope(&work, ["pull"]);
    assert_eq!(settings(&work), right);
}

#[test]
fn a_pull_repairs_every_setting_it_depends_on() {
    let native = Native::start();
    let work = native.checkout("work");
    native.scope(&work, ["pull"]);
    let right = settings(&work);
    let url = git_stdout(&work, ["config", "remote.scope.url"]);
    let api_url = git_stdout(&work, ["config", "scope.apiUrl"]);
    let helper = format!("credential.{url}.helper");
    let use_http_path = format!("credential.{url}.useHttpPath");
    let sign_in_first = format!("http.{url}.proactiveAuth");
    let no_redirects = format!("http.{url}.followRedirects");
    let breakages: [&[&str]; 10] = [
        &["--unset-all", &helper],
        &["--replace-all", &helper, "store"],
        &["--add", &helper, "store"],
        &["--unset", &use_http_path],
        &["--unset", &sign_in_first],
        &["--unset", &no_redirects],
        &[&use_http_path, "false"],
        &["--add", "scope.apiUrl", &api_url],
        &["--unset", "scope.gitOrigin"],
        &["remote.scope.pushurl", &url],
    ];
    for breakage in breakages {
        run_git(&work, [&["config", "--local"], breakage].concat());
        assert_ne!(settings(&work), right, "{breakage:?}");
        native.scope(&work, ["pull"]);
        assert_eq!(settings(&work), right, "{breakage:?}");
    }
}
