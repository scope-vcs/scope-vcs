use super::*;
use crate::lifecycle::{child_process_state, wait_status_exit_code};
use std::{
    io::Read,
    process::Command,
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
fn streaming_stdout_is_consumed_without_process_owned_buffering() {
    let mut command = Command::new("sh");
    command.arg("-c").arg("cat; printf diagnostic >&2");

    let output = run_with_stdout(
        &mut command,
        Some(b"streamed input".to_vec()),
        ProcessLimits::new(Duration::from_secs(1)),
        "streaming output",
        |mut stdout, _cancellation| {
            let mut retained = Vec::new();
            stdout.read_to_end(&mut retained)?;
            Ok::<_, std::io::Error>(retained)
        },
    )
    .unwrap();

    assert!(output.status.success());
    assert_eq!(output.value, b"streamed input");
    assert_eq!(output.stderr, b"diagnostic");
}

#[test]
fn stdin_reader_is_copied_incrementally() {
    let mut command = Command::new("sh");
    command.arg("-c").arg("wc -c");

    let output = run_with_stdin_reader(
        &mut command,
        std::io::repeat(b'x').take(3 * 1024 * 1024),
        ProcessLimits::new(Duration::from_secs(2)),
        "streaming input",
    )
    .unwrap();

    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "3145728");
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
fn streaming_stdout_timeout_cancels_a_stalled_consumer() {
    let mut command = Command::new("sh");
    command.arg("-c").arg("printf ready; sleep 5");
    let started_at = Instant::now();

    let error = run_with_stdout(
        &mut command,
        None,
        ProcessLimits::new(Duration::from_millis(50)),
        "stalled consumer",
        |_stdout, cancellation| {
            let stalled_at = Instant::now();
            while stalled_at.elapsed() < Duration::from_secs(5) {
                if cancellation.is_cancelled() {
                    return Err("cancelled");
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(())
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
fn streaming_stdout_consumer_failure_kills_the_child() {
    let mut command = Command::new("sh");
    command.arg("-c").arg("printf ready; sleep 5");
    let started_at = Instant::now();

    let error = run_with_stdout(
        &mut command,
        None,
        ProcessLimits::new(Duration::from_secs(10)),
        "rejected stream",
        |_stdout, _cancellation| Err::<(), _>("disk full"),
    )
    .unwrap_err();

    assert!(matches!(
        error,
        StreamingProcessError::Consumer("disk full")
    ));
    assert!(started_at.elapsed() < Duration::from_secs(2));
}

#[test]
fn timeout_covers_blocked_stdin_write() {
    let mut command = Command::new("sh");
    command.arg("-c").arg("sleep 5");
    let started_at = Instant::now();
    let error = run(
        &mut command,
        Some(vec![b'x'; 8 * 1024 * 1024]),
        ProcessLimits::new(Duration::from_millis(100)),
        "blocked input",
    )
    .unwrap_err();

    assert!(error.is_timeout());
    assert!(started_at.elapsed() < Duration::from_secs(2));
}

#[test]
fn stdout_limit_kills_descendants_holding_output_pipes() {
    let mut command = Command::new("sh");
    command.arg("-c").arg("(sleep 5) & printf 12345; sleep 5");
    let started_at = Instant::now();
    let error = run(
        &mut command,
        None,
        ProcessLimits::new(Duration::from_millis(250)).with_max_stdout_bytes(4),
        "descendant output limit",
    )
    .unwrap_err();

    assert!(error.is_stdout_limit());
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

#[test]
fn pre_cancelled_run_does_not_spawn() {
    let temp_dir = tempfile::tempdir().unwrap();
    let marker = temp_dir.path().join("spawned");
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg("printf spawned > \"$1\"")
        .arg("sh")
        .arg(&marker);
    let cancellation = ProcessCancellation::new();
    cancellation.cancel();

    let error = run_cancellable(
        &mut command,
        None,
        ProcessLimits::new(Duration::from_secs(1)),
        "pre-cancelled child",
        &cancellation,
    )
    .unwrap_err();

    assert!(matches!(
        error,
        ProcessError::Cancelled { ref action } if action == "pre-cancelled child"
    ));
    assert!(!marker.exists());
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

#[cfg(target_os = "linux")]
#[test]
fn exited_leader_stays_unreaped_until_its_process_group_is_killed() {
    let pid_file = tempfile::NamedTempFile::new().unwrap();
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg("sleep 30 & printf '%s %s' \"$$\" \"$!\" > \"$1\"")
        .arg("sh")
        .arg(pid_file.path());
    let pid_path = pid_file.path().to_owned();
    let observer = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(2);
        let (leader, descendant) = loop {
            let process_ids = std::fs::read_to_string(&pid_path)
                .unwrap_or_default()
                .split_whitespace()
                .filter_map(|value| value.parse::<u32>().ok())
                .collect::<Vec<_>>();
            if let [leader, descendant] = process_ids.as_slice()
                && child_process_state(*leader as usize).as_deref() == Some("Z")
            {
                break (*leader, *descendant);
            }
            assert!(Instant::now() < deadline, "leader did not exit");
            std::thread::sleep(Duration::from_millis(1));
        };
        let pinned_until = Instant::now() + Duration::from_millis(200);
        while Instant::now() < pinned_until {
            assert_eq!(
                child_process_state(leader as usize).as_deref(),
                Some("Z"),
                "leader {leader} was reaped while its process group still held output pipes"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        (leader, descendant)
    });

    let error = run(
        &mut command,
        None,
        ProcessLimits::new(Duration::from_secs(1)),
        "exited leader with live descendant",
    )
    .unwrap_err();
    let (leader, descendant) = observer.join().unwrap();

    assert!(error.is_timeout());
    assert_process_reaped(leader);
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

#[cfg(unix)]
#[test]
fn streaming_timeout_cancels_downstream_work_and_kills_descendants() {
    let pid_file = tempfile::NamedTempFile::new().unwrap();
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg("sleep 30 & descendant=$!; printf '%s' \"$descendant\" > \"$1\"; wait")
        .arg("sh")
        .arg(pid_file.path());
    let started_at = Instant::now();

    let error = run_with_stdout(
        &mut command,
        None,
        ProcessLimits::new(Duration::from_millis(100)),
        "stalled downstream consumer",
        |_stdout, cancellation| {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(cancellation.cancelled());
            assert!(cancellation.is_cancelled());
            Ok::<_, std::io::Error>(())
        },
    )
    .unwrap_err();

    assert!(matches!(
        error,
        StreamingProcessError::Process(ProcessError::TimedOut { .. })
    ));
    assert!(started_at.elapsed() < Duration::from_secs(2));

    let descendant = std::fs::read_to_string(pid_file.path())
        .unwrap()
        .parse::<usize>()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        let state = child_process_state(descendant);
        if state.as_deref().is_none_or(|state| state == "Z") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "descendant {descendant} survived timeout in state {state:?}"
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
fn stderr_is_drained_after_diagnostic_cap() {
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg("set -e; dd if=/dev/zero bs=1024 count=20 >&2 2>/dev/null; printf ok");

    let output = run(
        &mut command,
        None,
        ProcessLimits::new(Duration::from_secs(2)),
        "large stderr",
    )
    .unwrap();

    assert_eq!(output.stdout, b"ok");
}

#[test]
fn stdout_idle_limit_spares_steady_output_and_stops_a_silent_child() {
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg("for tick in 1 2 3 4; do printf x; sleep 0.1; done; sleep 5");
    let received = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let started_at = Instant::now();

    let error = run_with_stdout(
        &mut command,
        None,
        ProcessLimits::new(Duration::from_secs(5))
            .with_stdout_idle_timeout(Duration::from_millis(400)),
        "quiet stream",
        {
            let received = received.clone();
            move |mut stdout, _cancellation| {
                let mut byte = [0_u8; 1];
                while stdout.read(&mut byte)? > 0 {
                    received.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                Ok::<_, std::io::Error>(())
            }
        },
    )
    .unwrap_err();

    assert_eq!(
        error.to_string(),
        "quiet stream produced no output for 400ms"
    );
    assert_eq!(received.load(std::sync::atomic::Ordering::SeqCst), 4);
    assert!(started_at.elapsed() < Duration::from_secs(3));
}

#[cfg(target_os = "linux")]
#[test]
fn waiting_for_a_quiet_child_blocks_instead_of_polling() {
    let context_switches = || {
        std::fs::read_to_string("/proc/thread-self/status")
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("voluntary_ctxt_switches:"))
            .unwrap()
            .trim()
            .parse::<u64>()
            .unwrap()
    };
    let mut command = Command::new("sh");
    command.arg("-c").arg("sleep 0.2");
    let before = context_switches();

    run(
        &mut command,
        None,
        ProcessLimits::new(Duration::from_secs(5)),
        "quiet child",
    )
    .unwrap();

    let switches = context_switches() - before;
    assert!(switches < 20, "runner woke {switches} times");
}
