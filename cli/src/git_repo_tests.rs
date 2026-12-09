use super::*;
use crate::test_support::TempDir;
use std::{fs, path::Path, process::Command};

const REMOTE: &str = "https://scope.example/git/private/adam/random";

#[test]
fn authenticated_git_plans_keep_secrets_in_numbered_environment_config() {
    assert_auth_plan(
        git_clone_auth_plan(
            REMOTE,
            "scope_cli_secret",
            Some(Path::new("local-dir")),
            Some(2),
        ),
        &["clone", REMOTE, "local-dir"],
        2,
        &["Authorization: Bearer scope_cli_secret"],
    );
    assert_auth_plan(
        git_fetch_auth_plan(REMOTE, "scope", "main", "scope_cli_secret", Some(1)),
        &[
            "-c",
            "protocol.version=2",
            "fetch",
            "--no-tags",
            REMOTE,
            "+refs/heads/main:refs/remotes/scope/main",
        ],
        1,
        &["Authorization: Bearer scope_cli_secret"],
    );
    assert_auth_plan(
        git_push_ref_auth_plan(
            REMOTE,
            "1234567890123456789012345678901234567890",
            "refs/heads/requests/fix",
            "0987654321098765432109876543210987654321",
            "scope_cli_secret",
            &[],
            Some(2),
        ),
        &[
            "-c",
            "push.recurseSubmodules=no",
            "push",
            "--force-with-lease=refs/heads/requests/fix:0987654321098765432109876543210987654321",
            REMOTE,
            "1234567890123456789012345678901234567890:refs/heads/requests/fix",
        ],
        2,
        &["Authorization: Bearer scope_cli_secret"],
    );
    assert_auth_plan(
        git_fetch_refs_auth_plan(REMOTE, "scope", "scope_cli_secret", Some(1)),
        &["-c", "protocol.version=2", "fetch", "--prune", "scope"],
        1,
        &["Authorization: Bearer scope_cli_secret"],
    );
}

fn assert_auth_plan(plan: GitCommandPlan, args: &[&str], inherited_count: usize, headers: &[&str]) {
    assert_eq!(plan.args, args);
    assert!(!plan.args.iter().any(|arg| arg.contains("secret")));
    assert_eq!(
        plan.env[0],
        (
            "GIT_CONFIG_COUNT".into(),
            (inherited_count + headers.len()).to_string()
        )
    );
    for (offset, header) in headers.iter().enumerate() {
        let index = inherited_count + offset;
        assert_eq!(
            plan.env[offset * 2 + 1],
            (
                format!("GIT_CONFIG_KEY_{index}"),
                format!("http.{REMOTE}.extraHeader"),
            )
        );
        assert_eq!(
            plan.env[offset * 2 + 2],
            (format!("GIT_CONFIG_VALUE_{index}"), (*header).to_string(),)
        );
    }
}

#[test]
fn scope_remotes_push_through_the_view_they_fetch() {
    let dir = TempDir::git_repo("scope-push-address", "main");
    let root = dir.path();
    dir.run_git([
        "remote",
        "add",
        "scope",
        "https://scope.example/git/agent/adam/random",
    ]);
    dir.run_git([
        "remote",
        "set-url",
        "--push",
        "scope",
        "https://scope.example/git/private/adam/random",
    ]);

    clear_scope_push_address(root, "scope").unwrap();
    clear_scope_push_address(root, "scope").unwrap();

    let status = std::process::Command::new("git")
        .current_dir(root)
        .args(["config", "--get", "remote.scope.pushurl"])
        .status()
        .unwrap();
    assert!(!status.success());
}

#[test]
fn install_scope_fetch_auth_writes_secret_free_credential_helper_for_the_remote_view() {
    let dir = TempDir::git_repo("scope-fetch-auth", "main");
    let root = dir.path();
    let remote_url = "https://scope.example/git/private/adam/random";

    install_scope_fetch_auth(root, remote_url, "https://api.scope.example").unwrap();
    install_scope_fetch_auth(root, remote_url, "https://api.scope.example").unwrap();

    let helpers = git_config(
        root,
        &["--get-all", &format!("credential.{remote_url}.helper")],
    );
    assert_eq!(
        helpers.lines().collect::<Vec<_>>(),
        vec!["", SCOPE_GIT_CREDENTIAL_HELPER]
    );
    assert_eq!(
        git_config(root, &["--get-urlmatch", "credential.helper", remote_url]),
        SCOPE_GIT_CREDENTIAL_HELPER
    );
    assert_eq!(
        git_config(
            root,
            &["--get-urlmatch", "credential.useHttpPath", remote_url]
        ),
        "true"
    );
    assert_eq!(
        git_config(root, &["--get", "scope.apiUrl"]),
        "https://api.scope.example"
    );
    assert_eq!(
        git_config(root, &["--get", "scope.gitOrigin"]),
        "https://scope.example"
    );
    let config = fs::read_to_string(root.join(".git/config")).unwrap();
    assert!(
        !config.contains("scope_cli_secret"),
        "repo config must not persist Scope session tokens"
    );
}

fn git_config(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(root)
        .args(["config", "--local"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout)
        .unwrap()
        .trim_end()
        .to_string()
}

#[test]
fn install_scope_fetch_auth_rejects_config_injection() {
    let dir = TempDir::git_repo("scope-fetch-auth-injection", "main");
    let root = dir.path();
    assert!(
        install_scope_fetch_auth(
            root,
            "https://scope.example/git/private/adam/random\n[alias]",
            "https://api.scope.example",
        )
        .is_err()
    );
}

#[test]
fn changed_paths_preserve_whitespace_unicode_and_rename_identity() {
    let dir = TempDir::git_repo("exact-changed-paths", "main");
    dir.run_git(["config", "user.name", "Scope Test"]);
    dir.run_git(["config", "user.email", "scope@example.test"]);
    let names = [
        " leading ",
        "tab\tname",
        "line\nname",
        "café",
        "old -> name",
    ];
    for name in names {
        fs::write(dir.path().join(name), name).unwrap();
    }
    dir.run_git(["add", "."]);
    dir.run_git(["commit", "--quiet", "-m", "initial"]);
    let repo = GitRepo {
        root: dir.path().to_path_buf(),
    };
    let base = head_oid(&repo).unwrap();
    let initial = changed_paths_since_scope_base_at_commit(&repo, None, &base).unwrap();
    let actual = initial
        .iter()
        .map(|change| change.path.as_str())
        .collect::<BTreeSet<_>>();
    assert_eq!(actual, names.into_iter().collect());
    assert!(initial.iter().all(|change| change.previous_path.is_none()));

    fs::rename(
        dir.path().join("old -> name"),
        dir.path().join(" new\t→\nname "),
    )
    .unwrap();
    for name in &names[..4] {
        fs::write(dir.path().join(name), format!("modified {name}")).unwrap();
    }
    dir.run_git(["add", "."]);
    dir.run_git(["commit", "--quiet", "-m", "changes"]);
    let changes =
        changed_paths_since_scope_base_at_commit(&repo, Some(&base), &head_oid(&repo).unwrap())
            .unwrap();
    let rename = changes
        .iter()
        .find(|change| change.status.starts_with('R'))
        .unwrap();
    assert_eq!(rename.previous_path.as_deref(), Some("old -> name"));
    assert_eq!(rename.path, " new\t→\nname ");
    for name in &names[..4] {
        assert!(
            changes
                .iter()
                .any(|change| change.path == *name && change.status == "M")
        );
    }
}

#[cfg(unix)]
#[test]
fn changed_paths_reject_invalid_utf8_without_changing_path_identity() {
    use std::os::unix::ffi::OsStringExt;
    let dir = TempDir::git_repo("invalid-utf8-path", "main");
    let name = std::ffi::OsString::from_vec(vec![b'a', 0xff]);
    fs::write(dir.path().join(name), "content").unwrap();
    dir.run_git(["add", "."]);
    dir.run_git([
        "-c",
        "user.name=Scope Test",
        "-c",
        "user.email=scope@example.test",
        "commit",
        "--quiet",
        "-m",
        "initial",
    ]);
    let repo = GitRepo {
        root: dir.path().to_path_buf(),
    };
    let error = changed_paths_since_scope_base_at_commit(&repo, None, &head_oid(&repo).unwrap())
        .unwrap_err();
    assert_eq!(crate::error::exit_code(&error), 2);
    assert!(error.to_string().contains("not UTF-8"));
}
