use crate::support::*;
#[cfg(unix)]
use axum::{Json, Router, routing::get};
use scope_cli::repo_config::repo_config_path;
use std::fs;
#[cfg(unix)]
use std::{
    fs::File,
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::process::CommandExt,
    },
    process::{Child, Command, ExitStatus},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

#[test]
fn push_validates_config_before_login() {
    let dir = TempDir::new("invalid-config");
    create_repo_with_head(dir.path());
    add_unreachable_remote(dir.path(), "private");
    let config_path = repo_config_path(dir.path()).unwrap();
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    let mut invalid =
        serde_json::to_value(scope_domain::repo_config::RepoConfig::with_default_zone(
            scope_domain::views::ZoneId::parse("private").unwrap(),
        ))
        .unwrap();
    invalid["kind"] = "wrong".into();
    fs::write(config_path, serde_json::to_vec(&invalid).unwrap()).unwrap();
    scope_failure(
        dir.path(),
        ["push", "--main", "--no-review"],
        "repo config kind must be scope.repo-config",
    );
}

fn add_unreachable_remote(cwd: &std::path::Path, view: &str) {
    run_git(
        cwd,
        [
            "remote",
            "add",
            "scope",
            &format!("http://127.0.0.1:9/git/{view}/owner/repo"),
        ],
    );
}

fn configured_repo(label: &str) -> TempDir {
    let dir = TempDir::new(label);
    create_repo_with_head(dir.path());
    let config_path = repo_config_path(dir.path()).unwrap();
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    fs::write(
        config_path,
        serde_json::to_vec(&scope_domain::repo_config::RepoConfig::with_default_zone(
            scope_domain::views::ZoneId::parse("private").unwrap(),
        ))
        .unwrap(),
    )
    .unwrap();
    dir
}

#[test]
fn push_requires_explicit_main_before_any_repository_changes() {
    let dir = TempDir::new("push-explicit-main");
    create_repo_with_head(dir.path());
    let output = scope_command(dir.path())
        .args(["--json", "push", "--no-review"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let value: serde_json::Value = serde_json::from_str(
        String::from_utf8_lossy(&output.stderr)
            .lines()
            .last()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(value["code"], "bad_request");
    assert!(
        value["message"]
            .as_str()
            .unwrap()
            .contains("scope request push")
    );
    assert!(!repo_config_path(dir.path()).unwrap().exists());
}

#[cfg(unix)]
#[test]
fn ctrl_c_during_delayed_login_validation_exits_before_publish() {
    let dir = configured_repo("push-cancel-http");
    let request_started = Arc::new(AtomicBool::new(false));
    let publish_requests = Arc::new(AtomicUsize::new(0));
    let server = TestServer::new(
        Router::new()
            .route(
                "/v1/cli/session",
                get({
                    let request_started = Arc::clone(&request_started);
                    move || {
                        let request_started = Arc::clone(&request_started);
                        async move {
                            request_started.store(true, Ordering::Release);
                            std::future::pending::<()>().await;
                            Json(session_response("usr_test", "owner", "owner@example.test"))
                        }
                    }
                }),
            )
            .route(
                "/v1/repos/owner/repo/push-intents",
                axum::routing::post({
                    let publish_requests = Arc::clone(&publish_requests);
                    move || {
                        publish_requests.fetch_add(1, Ordering::AcqRel);
                        async { Json(serde_json::json!({})) }
                    }
                }),
            ),
    );
    let remote = format!("{}/git/private/owner/repo", server.api_url);
    run_git(dir.path(), ["remote", "add", "scope", &remote]);

    let mut command = server.command(dir.path());
    command.args(["push", "--main", "--no-review"]);
    let (terminal_output, mut child) = spawn_in_terminal(command);
    let request_deadline = Instant::now() + Duration::from_secs(2);
    while !request_started.load(Ordering::Acquire) && Instant::now() < request_deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(request_started.load(Ordering::Acquire));

    let cancelled_at = Instant::now();
    interrupt(&child);
    let status = wait_for_exit(
        &mut child,
        Duration::from_secs(2),
        "scope push did not cancel promptly during delayed HTTP",
    );
    assert_eq!(status.code(), Some(130), "{status:?}");
    assert!(cancelled_at.elapsed() < Duration::from_secs(2));
    assert_eq!(publish_requests.load(Ordering::Acquire), 0);
    let transcript = read_terminal(terminal_output);
    assert!(
        transcript
            .windows("Verifying login…".len())
            .any(|window| window == "Verifying login…".as_bytes()),
        "{}",
        String::from_utf8_lossy(&transcript)
    );
    assert!(transcript.ends_with(b"\r\x1b[2K"), "{transcript:?}");
}

#[cfg(unix)]
#[expect(unsafe_code)]
fn interrupt(child: &Child) {
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
}

#[cfg(unix)]
struct TestTerminal {
    output: File,
    _controlling: File,
}

#[cfg(unix)]
#[expect(unsafe_code)]
fn open_terminal(columns: u16) -> (File, File) {
    let mut master_fd = 0;
    let mut slave_fd = 0;
    let terminal_size = libc::winsize {
        ws_row: 24,
        ws_col: columns,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master_fd,
                &mut slave_fd,
                std::ptr::null_mut(),
                std::ptr::null(),
                &terminal_size,
            )
        },
        0
    );
    unsafe { (File::from_raw_fd(master_fd), File::from_raw_fd(slave_fd)) }
}

#[cfg(unix)]
#[expect(unsafe_code)]
fn spawn_in_terminal(mut command: Command) -> (TestTerminal, Child) {
    let (output, terminal) = open_terminal(80);
    let (controlling, controlling_terminal) = open_terminal(1);
    let controlling_fd = controlling_terminal.as_raw_fd();
    command
        .stdin(terminal.try_clone().unwrap())
        .stdout(terminal.try_clone().unwrap())
        .stderr(terminal);
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() == -1 || libc::ioctl(controlling_fd, libc::TIOCSCTTY as _, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command.spawn().unwrap();
    (
        TestTerminal {
            output,
            _controlling: controlling,
        },
        child,
    )
}

#[cfg(unix)]
fn wait_for_exit(child: &mut Child, within: Duration, stuck: &str) -> ExitStatus {
    let deadline = Instant::now() + within;
    while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    if child.try_wait().unwrap().is_none() {
        child.kill().ok();
        panic!("{stuck}");
    }
    child.wait().unwrap()
}

#[cfg(unix)]
fn read_terminal(terminal: TestTerminal) -> Vec<u8> {
    let mut terminal_output = terminal.output;
    let mut transcript = Vec::new();
    let mut buffer = [0_u8; 4096];
    loop {
        match terminal_output.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => transcript.extend_from_slice(&buffer[..count]),
            Err(error) if error.raw_os_error() == Some(libc::EIO) => break,
            Err(error) => panic!("read test terminal: {error}"),
        }
    }
    transcript
}
