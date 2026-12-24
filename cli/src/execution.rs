use anyhow::Context;
use scope_api_contract::CliSuccessEnvelope;
use serde::Serialize;
use std::{
    io::{self, IsTerminal, Write},
    sync::OnceLock,
};

#[derive(Debug, Default)]
pub struct Options {
    pub json: bool,
    pub non_interactive: bool,
    pub api_url: Option<String>,
    pub repository: Option<String>,
}

static OPTIONS: OnceLock<Options> = OnceLock::new();

pub fn configure(options: Options) -> anyhow::Result<()> {
    OPTIONS
        .set(options)
        .map_err(|_| anyhow::anyhow!("CLI execution options were already configured"))
}

pub(crate) fn options() -> &'static Options {
    OPTIONS.get_or_init(Options::default)
}

pub(crate) fn json() -> bool {
    options().json
}

pub(crate) fn interactive() -> bool {
    !options().non_interactive && io::stdin().is_terminal() && io::stderr().is_terminal()
}

pub(crate) fn emit<T: Serialize>(
    command: &'static str,
    result: &T,
    human_lines: Vec<String>,
) -> anyhow::Result<()> {
    if json() {
        let mut output = io::stdout().lock();
        serde_json::to_writer(&mut output, &CliSuccessEnvelope::new(command, result))
            .context("serialize command result")?;
        writeln!(output)?;
        return Ok(());
    }
    emit_human_lines(human_lines)
}

pub(crate) fn emit_human_lines(lines: Vec<String>) -> anyhow::Result<()> {
    if !json() && !lines.is_empty() {
        writeln!(io::stdout().lock(), "{}", lines.join("\n"))?;
    }
    Ok(())
}
