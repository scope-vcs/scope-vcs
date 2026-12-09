use crate::{ErrorCode, ErrorResponse};

pub const CLI_PROTOCOL_VERSION: u32 = 5;
pub const CLI_PROTOCOL_HEADER: &str = "x-scope-cli-protocol";
pub const CLI_VERSION_HEADER: &str = "x-scope-cli-version";
pub const CLI_BUILD_HEADER: &str = "x-scope-cli-build";
pub const CLI_INSTALL_COMMAND: &str = "curl -fsSL https://cli.scopevcs.com/install.sh | sh";

impl ErrorResponse {
    pub fn cli_upgrade_required(installed_protocol: Option<u32>) -> Self {
        let installed_label = installed_protocol
            .map(|protocol| protocol.to_string())
            .unwrap_or_else(|| "missing".to_string());
        let instruction = match installed_protocol {
            Some(protocol) if protocol > CLI_PROTOCOL_VERSION => format!(
                "This Scope CLI requires API protocol {protocol}. Retry after the Scope API is updated."
            ),
            _ => format!("Upgrade with `{CLI_INSTALL_COMMAND}`, then retry."),
        };
        let mut response = Self::new(
            ErrorCode::CliUpgradeRequired,
            format!(
                "installed Scope CLI protocol {installed_label}; this API supports protocol {CLI_PROTOCOL_VERSION}"
            ),
        )
        .with_instruction(instruction);
        response.fields.installed_protocol = installed_protocol;
        response.fields.supported_protocol = Some(CLI_PROTOCOL_VERSION);
        response.retryable =
            installed_protocol.is_some_and(|protocol| protocol > CLI_PROTOCOL_VERSION);
        response
    }
}
