mod lifecycle;
#[expect(unsafe_code)]
mod posix;
mod runner;
mod stdio;
mod wakeup;

pub use lifecycle::{
    configure_process_group, install_pid1_reaper_if_needed, kill_process_group, limit_file_size,
};
pub use runner::{
    ProcessCancellation, ProcessError, ProcessLimits, StreamedOutput, StreamingProcessError, run,
    run_cancellable, run_with_stdin_reader, run_with_stdout,
};
pub use stdio::{STDERR_DIAGNOSTIC_BYTES, truncated_stderr};

#[cfg(test)]
mod tests;
