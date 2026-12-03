use crate::SCOPE_SYSTEM_DISTINCT_ID;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProductActor<'a> {
    User(&'a str),
    System,
}

impl ProductActor<'_> {
    pub(crate) fn distinct_id(&self) -> &str {
        match self {
            Self::User(user_id) => user_id,
            Self::System => SCOPE_SYSTEM_DISTINCT_ID,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnalyticsEnvironment {
    Production,
    Test,
}

impl AnalyticsEnvironment {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Production => "production",
            Self::Test => "test",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventSource {
    Api,
    Web,
    Cli,
    CliDownloads,
    Git,
    Mcp,
    AutoMerge,
    GitHub,
}

impl EventSource {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::Web => "web",
            Self::Cli => "cli",
            Self::CliDownloads => "cli_downloads",
            Self::Git => "git",
            Self::Mcp => "mcp",
            Self::AutoMerge => "auto_merge",
            Self::GitHub => "github",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestMergeMode {
    Manual,
    AutoMerge,
}

impl RequestMergeMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::AutoMerge => "auto_merge",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestRevisionKind {
    Push,
    ContextReparent,
}

impl RequestRevisionKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Push => "push",
            Self::ContextReparent => "context_reparent",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InviteKind {
    Email,
    Link,
}

impl InviteKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Email => "email",
            Self::Link => "link",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpProtocolEra {
    Modern,
    Legacy,
}

impl McpProtocolEra {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Modern => "modern",
            Self::Legacy => "legacy",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpToolOutcome {
    Ok,
    InvalidArguments,
    PermissionDenied,
    NotFound,
    Error,
}

impl McpToolOutcome {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::InvalidArguments => "invalid_arguments",
            Self::PermissionDenied => "permission_denied",
            Self::NotFound => "not_found",
            Self::Error => "error",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CliArtifactDownload<'a> {
    pub version: &'a str,
    pub artifact: &'a str,
    pub target_triple: &'a str,
    pub os: &'a str,
    pub arch: &'a str,
    pub installer: CliInstaller,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CliInstaller {
    Shell,
    PowerShell,
    Direct,
}

impl CliInstaller {
    pub fn from_query(value: Option<&str>) -> Self {
        match value {
            Some("sh") => Self::Shell,
            Some("ps1") => Self::PowerShell,
            _ => Self::Direct,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Shell => "sh",
            Self::PowerShell => "ps1",
            Self::Direct => "direct",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CliSessionMethod {
    Browser,
    Device,
    ExchangeGrant,
}

impl CliSessionMethod {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Browser => "browser",
            Self::Device => "device",
            Self::ExchangeGrant => "exchange_grant",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestCloseOutcome {
    Closed,
    DraftDeleted,
}

impl RequestCloseOutcome {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::DraftDeleted => "draft_deleted",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProductOperation {
    Login,
    Push,
    Submit,
    Merge,
}

impl ProductOperation {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Push => "push",
            Self::Submit => "submit",
            Self::Merge => "merge",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationFailureReason {
    AuthenticationRejected,
    PermissionDenied,
    NotFound,
    InvalidInput,
    Conflict,
    RateLimited,
    Unavailable,
    Internal,
}

impl OperationFailureReason {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::AuthenticationRejected => "authentication_rejected",
            Self::PermissionDenied => "permission_denied",
            Self::NotFound => "not_found",
            Self::InvalidInput => "invalid_input",
            Self::Conflict => "conflict",
            Self::RateLimited => "rate_limited",
            Self::Unavailable => "unavailable",
            Self::Internal => "internal",
        }
    }
}
