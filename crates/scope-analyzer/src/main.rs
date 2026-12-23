use std::process::ExitCode;

fn main() -> ExitCode {
    scope_analyzer::command::run(std::env::args_os().skip(1))
}
