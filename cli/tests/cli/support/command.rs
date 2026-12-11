use std::{
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) fn scope_command(cwd: &Path) -> Command {
    let binary =
        std::env::var_os("SCOPE_TEST_BINARY").unwrap_or_else(|| env!("CARGO_BIN_EXE_scope").into());
    let mut command = Command::new(binary);
    command.current_dir(cwd);
    command.env(
        "SCOPE_API_URL",
        format!("http://127.0.0.1:9/scope-cli-test-{}", unix_nanos()),
    );
    command
}

fn unix_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}
