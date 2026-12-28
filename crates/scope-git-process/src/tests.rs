use super::*;
use crate::lifecycle::{child_process_state, wait_status_exit_code};
use std::{
    io::{BufRead as _, BufReader, Write as _},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[test]
fn pid1_reaper_preserves_exit_and_signal_statuses() {
    assert_eq!(wait_status_exit_code(7 << 8), 7);
    assert_eq!(wait_status_exit_code(libc::SIGKILL), 128 + libc::SIGKILL);
}

#[test]
fn stdout_limit_accepts_exact_boundary_and_rejects_one_more_byte() {
    let mut exact = Command::new("sh");
    exact.arg("-c").arg("printf 1234");
    let output = run(
        &mut exact,
        None,
        ProcessLimits::new(Duration::from_secs(1)).with_max_stdout_bytes(4),
        "exact output",
    )
    .unwrap();
    assert_eq!(output.stdout, b"1234");

    let mut oversized = Command::new("sh");
    oversized.arg("-c").arg("printf 12345");
    let error = run(
        &mut oversized,
        None,
        ProcessLimits::new(Duration::from_secs(1)).with_max_stdout_bytes(4),
        "oversized output",
    )
    .unwrap_err();
    assert!(error.is_stdout_limit());
    assert_eq!(
        error.to_string(),
        "oversized output stdout exceeded 4 bytes"
    );
}

#[test]
fn streaming_stdout_timeout_kills_the_child() {
    let mut command = Command::new("sh");
    command.arg("-c").arg("printf ready; sleep 5");
    let started_at = Instant::now();

    let error = run_with_stdout(
        &mut command,
        None,
        ProcessLimits::new(Duration::from_millis(50)),
        "slow stream",
        |mut stdout, _cancellation| {
            std::io::copy(&mut stdout, &mut std::io::sink())?;
            Ok::<_, std::io::Error>(())
        },
    )
    .unwrap_err();

    assert!(matches!(
        error,
        StreamingProcessError::Process(ProcessError::TimedOut { .. })
    ));
    assert!(started_at.elapsed() < Duration::from_secs(2));
}

#[test]
fn timeout_kills_descendants_holding_output_pipes() {
    let mut command = Command::new("sh");
    command.arg("-c").arg("(sleep 5) & sleep 5");
    let started_at = Instant::now();
    let error = run(
        &mut command,
        None,
        ProcessLimits::new(Duration::from_millis(25)),
        "descendant timeout",
    )
    .unwrap_err();

    assert!(error.is_timeout());
    assert!(started_at.elapsed() < Duration::from_secs(2));
}

#[cfg(unix)]
#[test]
fn cancellation_kills_and_reaps_child_and_descendant_holding_pipes() {
    let pid_file = tempfile::NamedTempFile::new().unwrap();
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg("sleep 30 & descendant=$!; printf '%s %s' \"$$\" \"$descendant\" > \"$1\"; wait")
        .arg("sh")
        .arg(pid_file.path());
    let cancellation = ProcessCancellation::new();
    let canceller = cancellation.clone();
    let pid_path = pid_file.path().to_owned();
    let cancellation_thread = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let process_ids = std::fs::read_to_string(&pid_path)
                .unwrap_or_default()
                .split_whitespace()
                .filter_map(|value| value.parse::<u32>().ok())
                .collect::<Vec<_>>();
            if let [child, descendant] = process_ids.as_slice() {
                canceller.cancel();
                return (*child, *descendant);
            }
            assert!(
                Instant::now() < deadline,
                "child did not publish its process ids"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    let started_at = Instant::now();

    let error = run_cancellable(
        &mut command,
        None,
        ProcessLimits::new(Duration::from_secs(10)),
        "cancelled process tree",
        &cancellation,
    )
    .unwrap_err();
    let (child, descendant) = cancellation_thread.join().unwrap();

    assert!(matches!(
        error,
        ProcessError::Cancelled { ref action } if action == "cancelled process tree"
    ));
    assert!(started_at.elapsed() < Duration::from_secs(2));
    assert_process_reaped(child);
    assert_process_gone(descendant);
}

#[cfg(unix)]
fn assert_process_reaped(pid: u32) {
    let pid = pid as libc::pid_t;
    assert_eq!(
        crate::posix::send_signal(pid, 0)
            .unwrap_err()
            .raw_os_error(),
        Some(libc::ESRCH)
    );
    assert_eq!(
        crate::posix::try_wait_child(pid)
            .unwrap_err()
            .raw_os_error(),
        Some(libc::ECHILD)
    );
}

#[cfg(unix)]
fn assert_process_gone(pid: u32) {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let state = child_process_state(pid as usize);
        if state.is_none() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "descendant {pid} was not reaped; current state: {state:?}"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn unwinding_after_spawn_kills_and_reaps_the_owned_process() {
    let mut command = Command::new("sh");
    command.args(["-c", "exec sleep 60"]);
    configure_process_group(&mut command);
    let child = command.spawn().unwrap();
    let pid = child.id();
    let result = std::panic::catch_unwind(move || {
        let _child = crate::lifecycle::ChildGuard::new(child);
        panic!("injected runner setup panic");
    });
    assert!(result.is_err());
    assert_process_reaped(pid);
}

#[test]
fn a_file_size_limit_stops_a_child_from_filling_the_disk() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("large");
    let write = |max_bytes: u64| {
        let mut command = Command::new("dd");
        command
            .args(["if=/dev/zero", "bs=1024", "count=64"])
            .arg(format!("of={}", path.display()));
        crate::limit_file_size(&mut command, max_bytes);
        command.output().unwrap().status.success()
    };
    assert!(write(64 * 1024));
    assert!(!write(8 * 1024));
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 8 * 1024);
}

#[cfg(target_os = "linux")]
#[test]
fn a_memory_limit_stops_a_child_that_needs_more() {
    const MEBIBYTE: u64 = 1024 * 1024;
    let copy = |max_bytes: u64| {
        let mut command = Command::new("sh");
        let copy_once_told = "read -r _; exec dd if=/dev/zero of=/dev/null bs=64M count=1";
        command.args(["-c", copy_once_told]);
        let limits = ProcessLimits::new(Duration::from_secs(30)).with_max_memory_bytes(max_bytes);
        run(&mut command, Some(b"start\n".to_vec()), limits, "copy").unwrap()
    };
    assert!(copy(128 * MEBIBYTE).status.success());
    assert!(!copy(32 * MEBIBYTE).status.success());
}

#[cfg(target_os = "linux")]
#[test]
fn a_memory_limit_never_raises_one_the_child_already_has() {
    let mut child = Command::new("sh")
        .args(["-c", "ulimit -d 4096; echo ready; read -r _; ulimit -d"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map(crate::lifecycle::ChildGuard::new)
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    assert_eq!(lines.next().unwrap().unwrap(), "ready");
    child.limit_memory(64 * 1024 * 1024).unwrap();
    child.stdin.take().unwrap().write_all(b"go\n").unwrap();
    assert_eq!(lines.next().unwrap().unwrap(), "4096");
    child.reap().unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn a_child_gets_a_memory_limit_only_when_asked() {
    let limit = |limits: ProcessLimits| {
        let mut command = Command::new("sh");
        command.args(["-c", "read -r _; ulimit -d"]);
        let output = run(&mut command, Some(b"go\n".to_vec()), limits, "limit").unwrap();
        String::from_utf8(output.stdout).unwrap()
    };
    let own = Command::new("sh")
        .args(["-c", "ulimit -d"])
        .output()
        .unwrap();
    let usual = ProcessLimits::new(Duration::from_secs(30));
    assert_eq!(limit(usual).as_bytes(), own.stdout);
    assert_eq!(limit(usual.or_max_memory_bytes(4096 * 1024)), "4096\n");
    let asked = usual.with_max_memory_bytes(8192 * 1024);
    assert_eq!(limit(asked.or_max_memory_bytes(4096 * 1024)), "8192\n");
}
