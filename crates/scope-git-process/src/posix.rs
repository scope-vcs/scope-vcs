use std::{io, os::unix::process::CommandExt as _, process::Command};

pub(crate) fn limit_file_size(command: &mut Command, max_bytes: u64) {
    let limit = libc::rlimit {
        rlim_cur: max_bytes,
        rlim_max: max_bytes,
    };
    unsafe {
        command.pre_exec(move || {
            if libc::signal(libc::SIGXFSZ, libc::SIG_IGN) == libc::SIG_ERR
                || libc::setrlimit(libc::RLIMIT_FSIZE, &limit) == -1
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn limit_memory(process_id: libc::pid_t, max_bytes: u64) -> io::Result<()> {
    let mut current = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    let unchanged = std::ptr::null();
    if unsafe { libc::prlimit(process_id, libc::RLIMIT_DATA, unchanged, &mut current) } == -1 {
        return Err(io::Error::last_os_error());
    }
    let limit = libc::rlimit {
        rlim_cur: max_bytes.min(current.rlim_cur),
        rlim_max: max_bytes.min(current.rlim_max),
    };
    let previous = std::ptr::null_mut();
    if unsafe { libc::prlimit(process_id, libc::RLIMIT_DATA, &limit, previous) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn limit_memory(_process_id: libc::pid_t, _max_bytes: u64) -> io::Result<()> {
    Ok(())
}

pub(crate) fn send_signal(process_id: libc::pid_t, signal: libc::c_int) -> io::Result<()> {
    if unsafe { libc::kill(process_id, signal) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn send_group_signal(process_group: libc::pid_t, signal: libc::c_int) -> io::Result<()> {
    send_signal(-process_group, signal)
}

pub(crate) fn try_wait_child(process_id: libc::pid_t) -> io::Result<Option<(libc::pid_t, i32)>> {
    let mut status = 0;
    let reaped = unsafe { libc::waitpid(process_id, &mut status, libc::WNOHANG) };
    if reaped == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok((reaped != 0).then_some((reaped, status)))
}

pub(crate) fn wait_for_exit_without_reaping(process_id: libc::pid_t) -> io::Result<()> {
    let process_id = libc::id_t::try_from(process_id).map_err(io::Error::other)?;
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let waited = unsafe {
            libc::waitid(
                libc::P_PID,
                process_id,
                &mut info,
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        if waited == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

pub(crate) fn install_signal_handler(
    signal: libc::c_int,
    handler: extern "C" fn(libc::c_int),
) -> io::Result<()> {
    let result = unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handler as *const () as usize;
        action.sa_flags = 0;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(signal, &action, std::ptr::null_mut())
    };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
