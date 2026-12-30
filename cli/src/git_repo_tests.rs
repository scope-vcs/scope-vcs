use super::*;
use crate::test_support::TempDir;
use std::{fs, path::Path};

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
            (inherited_count + headers.len() + 2).to_string()
        )
    );
    let [redirects, sign_in] = [0, 1].map(|entry| inherited_count + headers.len() + entry);
    assert_eq!(
        plan.env[headers.len() * 2 + 1..],
        [
            (
                format!("GIT_CONFIG_KEY_{redirects}"),
                format!("http.{REMOTE}.followredirects")
            ),
            (format!("GIT_CONFIG_VALUE_{redirects}"), "false".to_string()),
            (
                format!("GIT_CONFIG_KEY_{sign_in}"),
                format!("http.{REMOTE}.proactiveauth")
            ),
            (format!("GIT_CONFIG_VALUE_{sign_in}"), "none".to_string()),
        ]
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

#[test]
fn branch_configuration_waits_for_another_worktree_to_finish_writing() {
    let dir = TempDir::git_repo("config-lock", "main");
    let repo = GitRepo {
        root: dir.path().to_path_buf(),
    };
    let lock = dir.path().join(".git/config.lock");
    fs::write(&lock, "").unwrap();
    std::thread::scope(|scope| {
        let write = scope.spawn(|| set_branch_config_value(&repo, "main", "scopeRequestId", "req"));
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!write.is_finished());
        fs::remove_file(&lock).unwrap();
        write.join().unwrap().unwrap();
    });
    let saved = branch_config_value(&repo, "main", "scopeRequestId").unwrap();
    assert_eq!(saved.as_deref(), Some("req"));
}

#[cfg(unix)]
#[test]
fn a_first_push_sends_one_commit_and_leaves_the_repository_alone() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::git_repo("first-push", "main");
    for commit in ["one", "two", "three"] {
        fs::write(dir.path().join("file"), commit).unwrap();
        dir.run_git(["add", "."]);
        dir.run_git([
            "-c",
            "user.name=Scope Test",
            "-c",
            "user.email=scope@example.test",
            "commit",
            "--quiet",
            "-m",
            commit,
        ]);
    }
    let hook = dir.path().join(".git/hooks/pre-push");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, "#!/bin/sh\ngit rev-list --count HEAD >> .git/seen\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let repo = GitRepo {
        root: dir.path().to_path_buf(),
    };
    let head = head_oid(&repo).unwrap();
    let state = || {
        let refs = git_text_in_repo(&repo, &["for-each-ref"]).unwrap();
        let config = fs::read_to_string(dir.path().join(".git/config")).unwrap();
        (refs, config, dir.path().join(".git/shallow").exists())
    };
    let before = state();

    for (accepts_shallow, commits) in [("true", "1"), ("false", "3")] {
        let server = TempDir::git_repo("first-push-server", "unused");
        server.run_git(["config", "receive.shallowUpdate", accepts_shallow]);
        let destination = format!("file://{}", server.path().display());
        let bearer = crate::api::Bearer::Issued("token");
        push_first_commit_with_bearer(&repo, &destination, &head, "refs/heads/main", bearer)
            .unwrap();
        let received = git_line(server.path(), &["rev-list", "--count", "main"]).unwrap();
        assert_eq!(received, commits);
        assert_eq!(state(), before);
        let seen = fs::read_to_string(dir.path().join(".git/seen")).unwrap();
        assert_eq!(seen, "3\n");
        fs::remove_file(dir.path().join(".git/seen")).unwrap();
    }
}
