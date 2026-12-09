use crate::error::CliError;
use scope_api_contract::{ErrorCode, ErrorResponse};
use std::io::{self, Write};

pub(super) fn require_confirmation(prompt: &str, yes: bool) -> anyhow::Result<()> {
    if yes {
        return Ok(());
    }
    if crate::execution::json() || !crate::execution::interactive() {
        return Err(CliError::new(ErrorResponse::new(
            ErrorCode::BadRequest,
            format!("{prompt}; rerun with --yes to confirm"),
        ))
        .into());
    }
    eprint!("{prompt}\nContinue? [y/N] ");
    io::stderr().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    confirmation_answer(&answer)
}

fn confirmation_answer(answer: &str) -> anyhow::Result<()> {
    if matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        Ok(())
    } else {
        Err(CliError::new(ErrorResponse::new(ErrorCode::BadRequest, "cancelled")).into())
    }
}
