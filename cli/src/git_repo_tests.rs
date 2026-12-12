use super::*;
use crate::test_support::TempDir;
use std::{fs, path::Path};

const REMOTE: &str = "https://scope.example/git/private/adam/random";

#[test]
fn authenticated_git_commands_keep_secrets_in_numbered_environment_config() {
    let auth = |inherited| GitAuth {
        url: REMOTE,
        bearer: crate::api::Bearer::Issued("scope_cli_secret"),
        inherited,
    };
    assert_auth_command(
        auth(2).clone_repo(Some(Path::new("local-dir"))).unwrap(),
        &["clone", REMOTE, "local-dir"],
        2,
        &["Authorization: Bearer scope_cli_secret"],
    );
    assert_auth_command(
        auth(1).fetch_branch("scope", "main").unwrap(),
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
    assert_auth_command(
        auth(2)
            .push(
                "1234567890123456789012345678901234567890",
                "refs/heads/requests/fix",
                "0987654321098765432109876543210987654321",
                &["Scope-Request-Base-Version: 7".into()],
            )
            .unwrap(),
        &[
            "-c",
            "push.recurseSubmodules=no",
            "push",
            "--force-with-lease=refs/heads/requests/fix:0987654321098765432109876543210987654321",
            REMOTE,
            "1234567890123456789012345678901234567890:refs/heads/requests/fix",
        ],
        2,
        &[
            "Authorization: Bearer scope_cli_secret",
            "Scope-Request-Base-Version: 7",
        ],
    );
    assert_auth_command(
        auth(1).fetch_remote("scope").unwrap(),
        &["-c", "protocol.version=2", "fetch", "--prune", "scope"],
        1,
        &["Authorization: Bearer scope_cli_secret"],
    );
}

fn assert_auth_command(command: Command, args: &[&str], inherited_count: usize, headers: &[&str]) {
    assert!(command.get_args().eq(args.iter().copied()));
    assert!(
        !command
            .get_args()
            .any(|arg| arg.to_string_lossy().contains("secret"))
    );
    let env = command
        .get_envs()
        .map(|(key, value)| (key.to_str().unwrap(), value.unwrap().to_str().unwrap()))
        .collect::<std::collections::HashMap<_, _>>();
    assert_eq!(
        env["GIT_CONFIG_COUNT"],
        (inherited_count + headers.len()).to_string()
    );
    for (index, header) in (inherited_count..).zip(headers) {
        assert_eq!(
            env[format!("GIT_CONFIG_KEY_{index}").as_str()],
            format!("http.{REMOTE}.extraHeader")
        );
        assert_eq!(env[format!("GIT_CONFIG_VALUE_{index}").as_str()], *header);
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
