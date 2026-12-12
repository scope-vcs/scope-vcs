use crate::SCOPE_SYSTEM_DISTINCT_ID;

macro_rules! str_enums {
    ($($name:ident { $($variant:ident => $value:literal,)+ })+) => {
        $(
            #[derive(Clone, Copy, Debug, PartialEq, Eq)]
            pub enum $name {
                $($variant,)+
            }

            impl $name {
                pub(crate) fn as_str(self) -> &'static str {
                    match self {
                        $(Self::$variant => $value,)+
                    }
                }
            }
        )+
    };
}

str_enums! {
    AnalyticsEnvironment {
        Production => "production",
        Test => "test",
    }
    EventSource {
        Api => "api",
        Web => "web",
        Cli => "cli",
        CliDownloads => "cli_downloads",
        Git => "git",
        Mcp => "mcp",
        AutoMerge => "auto_merge",
        GitHub => "github",
    }
    RequestMergeMode {
        Manual => "manual",
        AutoMerge => "auto_merge",
    }
    RequestRevisionKind {
        Push => "push",
        ContextReparent => "context_reparent",
    }
    InviteKind {
        Email => "email",
        Link => "link",
    }
    McpProtocolEra {
        Modern => "modern",
        Legacy => "legacy",
    }
    McpToolOutcome {
        Ok => "ok",
        InvalidArguments => "invalid_arguments",
        PermissionDenied => "permission_denied",
        NotFound => "not_found",
        Error => "error",
    }
    CliInstaller {
        Shell => "sh",
        PowerShell => "ps1",
        Direct => "direct",
    }
    CliSessionMethod {
        Browser => "browser",
        Device => "device",
        ExchangeGrant => "exchange_grant",
    }
    RequestCloseOutcome {
        Closed => "closed",
        DraftDeleted => "draft_deleted",
    }
    ProductOperation {
        Login => "login",
        Push => "push",
        Submit => "submit",
        Merge => "merge",
    }
    OperationFailureReason {
        AuthenticationRejected => "authentication_rejected",
        PermissionDenied => "permission_denied",
        NotFound => "not_found",
        InvalidInput => "invalid_input",
        Conflict => "conflict",
        RateLimited => "rate_limited",
        Unavailable => "unavailable",
        Internal => "internal",
    }
}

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

#[derive(Clone, Copy, Debug)]
pub struct CliArtifactDownload<'a> {
    pub version: &'a str,
    pub artifact: &'a str,
    pub target_triple: &'a str,
    pub os: &'a str,
    pub arch: &'a str,
    pub installer: CliInstaller,
}

impl CliInstaller {
    pub fn from_query(value: Option<&str>) -> Self {
        match value {
            Some("sh") => Self::Shell,
            Some("ps1") => Self::PowerShell,
            _ => Self::Direct,
        }
    }
}
