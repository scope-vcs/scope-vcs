use crate::error::DomainError;

pub const MAX_PENDING_DEVICE_LOGINS: u64 = 1024;
pub const MAX_DEVICE_LOGIN_STARTS_PER_WINDOW: u64 = 60;
const DEVICE_LOGIN_START_WINDOW_SECS: u64 = 60;
const MAX_PENDING_BROWSER_LOGINS: u64 = 1024;
pub const MAX_BROWSER_LOGIN_STARTS_PER_WINDOW: u64 = 60;
const BROWSER_LOGIN_START_WINDOW_SECS: u64 = 60;

pub fn enforce_device_login_start_rate_limit(
    pending_count: u64,
    window_count: u64,
) -> Result<(), DomainError> {
    if pending_count >= MAX_PENDING_DEVICE_LOGINS {
        return Err(DomainError::rate_limited(
            "too many pending CLI device logins",
        ));
    }
    if window_count >= MAX_DEVICE_LOGIN_STARTS_PER_WINDOW {
        return Err(DomainError::rate_limited(
            "too many CLI device login starts",
        ));
    }
    Ok(())
}

pub fn enforce_browser_login_start_rate_limit(
    pending_count: u64,
    window_count: u64,
) -> Result<(), DomainError> {
    if pending_count >= MAX_PENDING_BROWSER_LOGINS {
        return Err(DomainError::rate_limited(
            "too many pending CLI browser logins",
        ));
    }
    if window_count >= MAX_BROWSER_LOGIN_STARTS_PER_WINDOW {
        return Err(DomainError::rate_limited(
            "too many CLI browser login starts",
        ));
    }
    Ok(())
}

pub fn device_login_start_window_start(now: u64) -> u64 {
    now.saturating_sub(DEVICE_LOGIN_START_WINDOW_SECS)
}

pub fn browser_login_start_window_start(now: u64) -> u64 {
    now.saturating_sub(BROWSER_LOGIN_START_WINDOW_SECS)
}

pub struct DeviceLoginCompletionState {
    pub expires_at_unix: u64,
    pub completed: bool,
}

pub enum DeviceLoginCompletionDecision {
    Expired,
    Complete,
}

pub fn decide_device_login_completion(
    state: DeviceLoginCompletionState,
    now: u64,
) -> Result<DeviceLoginCompletionDecision, DomainError> {
    if now >= state.expires_at_unix {
        return Ok(DeviceLoginCompletionDecision::Expired);
    }
    if state.completed {
        return Err(DomainError::conflict("CLI login already completed"));
    }
    Ok(DeviceLoginCompletionDecision::Complete)
}

pub struct DeviceLoginPollState {
    pub expires_at_unix: u64,
    pub consumed: bool,
    pub completed_user_id: Option<String>,
}

pub enum DeviceLoginPollDecision {
    Expired,
    Pending { expires_at_unix: u64 },
    Complete { user_id: String },
}

pub fn decide_device_login_poll(
    state: DeviceLoginPollState,
    now: u64,
) -> Result<DeviceLoginPollDecision, DomainError> {
    if now >= state.expires_at_unix {
        return Ok(DeviceLoginPollDecision::Expired);
    }
    if state.consumed {
        return Err(DomainError::conflict("CLI device login already consumed"));
    }
    let Some(user_id) = state.completed_user_id else {
        return Ok(DeviceLoginPollDecision::Pending {
            expires_at_unix: state.expires_at_unix,
        });
    };
    Ok(DeviceLoginPollDecision::Complete { user_id })
}

pub struct BrowserLoginCompletionState {
    pub expires_at_unix: u64,
    pub consumed: bool,
    pub completed: bool,
}

pub enum BrowserLoginCompletionDecision {
    Expired,
    Complete,
}

pub fn decide_browser_login_completion(
    state: BrowserLoginCompletionState,
    now: u64,
) -> Result<BrowserLoginCompletionDecision, DomainError> {
    if now >= state.expires_at_unix {
        return Ok(BrowserLoginCompletionDecision::Expired);
    }
    if state.consumed {
        return Err(DomainError::conflict("CLI browser login already consumed"));
    }
    if state.completed {
        return Err(DomainError::conflict("CLI browser login already completed"));
    }
    Ok(BrowserLoginCompletionDecision::Complete)
}

pub struct BrowserLoginExchangeState {
    pub expires_at_unix: u64,
    pub consumed: bool,
    pub request_secret_hash: String,
    pub callback_code_hash: Option<String>,
    pub completed_user_id: Option<String>,
}

pub enum BrowserLoginExchangeDecision {
    Expired,
    Complete { user_id: String },
}

pub fn decide_browser_login_exchange(
    state: BrowserLoginExchangeState,
    now: u64,
    request_secret_hash: &str,
    callback_code_hash: &str,
) -> Result<BrowserLoginExchangeDecision, DomainError> {
    if now >= state.expires_at_unix {
        return Ok(BrowserLoginExchangeDecision::Expired);
    }
    if state.consumed {
        return Err(DomainError::conflict("CLI browser login already consumed"));
    }
    if state.request_secret_hash != request_secret_hash {
        return Err(DomainError::authentication_failed(
            "invalid CLI browser login secret",
        ));
    }
    if state.callback_code_hash.as_deref() != Some(callback_code_hash) {
        return Err(DomainError::authentication_failed(
            "invalid CLI browser login code",
        ));
    }
    let Some(user_id) = state.completed_user_id else {
        return Err(DomainError::conflict("CLI browser login is pending"));
    };
    Ok(BrowserLoginExchangeDecision::Complete { user_id })
}

pub struct CliExchangeGrantState {
    pub expires_at_unix: u64,
    pub consumed: bool,
    pub user_id: String,
}

pub enum CliExchangeGrantDecision {
    Expired,
    Complete { user_id: String },
}

pub fn decide_cli_exchange_grant(
    state: CliExchangeGrantState,
    now: u64,
) -> Result<CliExchangeGrantDecision, DomainError> {
    if now >= state.expires_at_unix {
        return Ok(CliExchangeGrantDecision::Expired);
    }
    if state.consumed {
        return Err(DomainError::conflict("CLI exchange token already used"));
    }
    Ok(CliExchangeGrantDecision::Complete {
        user_id: state.user_id,
    })
}

pub const CLI_SESSION_IDLE_EXPIRY_SECS: u64 = 30 * 24 * 60 * 60;
pub const CLI_SESSION_TOKEN_ROTATION_AGE_SECS: u64 = 24 * 60 * 60;
pub const CLI_SESSION_RETIRED_TOKEN_GRACE_SECS: u64 = 2 * 60;

pub fn cli_session_expires_at(now: u64) -> u64 {
    now + CLI_SESSION_IDLE_EXPIRY_SECS
}

pub struct CliSessionState {
    pub expires_at_unix: u64,
    pub revoked: bool,
    pub user_id: String,
    pub token_issued_at_unix: u64,
}

pub enum PresentedCliSessionToken {
    Current,
    Retired { retired_at_unix: u64 },
}

pub enum ActiveCliSessionToken {
    Current { rotation_due: bool },
    Superseded,
}

pub enum CliSessionUseDecision {
    Expired,
    RevokeForReuse,
    Active {
        user_id: String,
        token: ActiveCliSessionToken,
        valid_until_unix: u64,
    },
}

pub fn decide_cli_session_use(
    state: CliSessionState,
    presented: PresentedCliSessionToken,
    now: u64,
) -> Result<CliSessionUseDecision, DomainError> {
    if now >= state.expires_at_unix {
        return Ok(CliSessionUseDecision::Expired);
    }
    if state.revoked {
        return Err(DomainError::authentication_failed("CLI session revoked"));
    }
    let (token, valid_until_unix) = match presented {
        PresentedCliSessionToken::Current => (
            ActiveCliSessionToken::Current {
                rotation_due: now
                    >= state
                        .token_issued_at_unix
                        .saturating_add(CLI_SESSION_TOKEN_ROTATION_AGE_SECS),
            },
            state.expires_at_unix,
        ),
        PresentedCliSessionToken::Retired { retired_at_unix }
            if now < retired_at_unix.saturating_add(CLI_SESSION_RETIRED_TOKEN_GRACE_SECS) =>
        {
            (
                ActiveCliSessionToken::Superseded,
                state
                    .expires_at_unix
                    .min(retired_at_unix.saturating_add(CLI_SESSION_RETIRED_TOKEN_GRACE_SECS)),
            )
        }
        PresentedCliSessionToken::Retired { .. } => {
            return Ok(CliSessionUseDecision::RevokeForReuse);
        }
    };
    Ok(CliSessionUseDecision::Active {
        user_id: state.user_id,
        token,
        valid_until_unix,
    })
}

pub const CLI_SESSION_TOKEN_PREFIX: &str = "scope_cli_";
pub const CLI_SESSION_TOKEN_SECRET_BYTES: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliSessionSecret(String);

impl CliSessionSecret {
    pub fn from_random_bytes(bytes: [u8; CLI_SESSION_TOKEN_SECRET_BYTES]) -> Self {
        Self(format!("{CLI_SESSION_TOKEN_PREFIX}{}", hex::encode(bytes)))
    }

    pub fn parse(token: &str) -> Result<Self, DomainError> {
        let well_formed = token
            .strip_prefix(CLI_SESSION_TOKEN_PREFIX)
            .is_some_and(|secret| {
                secret.len() == CLI_SESSION_TOKEN_SECRET_BYTES * 2
                    && secret
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            });
        if !well_formed {
            return Err(DomainError::invalid_input(
                "CLI session token must be scope_cli_ followed by 64 lowercase hex digits",
            ));
        }
        Ok(Self(token.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

pub enum ProposedCliSessionTokenUse {
    Unused,
    CurrentForThisSession,
    Taken,
}

pub enum CliSessionRotationDecision {
    Expired,
    RevokeForReuse,
    Rotate {
        user_id: String,
        expires_at_unix: u64,
    },
    AlreadyRotated {
        user_id: String,
        expires_at_unix: u64,
    },
}

pub fn decide_cli_session_rotation(
    state: CliSessionState,
    presented: PresentedCliSessionToken,
    proposed: ProposedCliSessionTokenUse,
    now: u64,
) -> Result<CliSessionRotationDecision, DomainError> {
    let expires_at_unix = state.expires_at_unix;
    let (user_id, token) = match decide_cli_session_use(state, presented, now)? {
        CliSessionUseDecision::Expired => return Ok(CliSessionRotationDecision::Expired),
        CliSessionUseDecision::RevokeForReuse => {
            return Ok(CliSessionRotationDecision::RevokeForReuse);
        }
        CliSessionUseDecision::Active { user_id, token, .. } => (user_id, token),
    };
    match (token, proposed) {
        (ActiveCliSessionToken::Current { .. }, ProposedCliSessionTokenUse::Unused) => {
            Ok(CliSessionRotationDecision::Rotate {
                user_id,
                expires_at_unix: cli_session_expires_at(now),
            })
        }
        (ActiveCliSessionToken::Superseded, ProposedCliSessionTokenUse::CurrentForThisSession) => {
            Ok(CliSessionRotationDecision::AlreadyRotated {
                user_id,
                expires_at_unix,
            })
        }
        (ActiveCliSessionToken::Superseded, ProposedCliSessionTokenUse::Unused) => Err(
            DomainError::conflict("CLI session token was already rotated"),
        ),
        (
            ActiveCliSessionToken::Current { .. },
            ProposedCliSessionTokenUse::CurrentForThisSession | ProposedCliSessionTokenUse::Taken,
        )
        | (ActiveCliSessionToken::Superseded, ProposedCliSessionTokenUse::Taken) => Err(
            DomainError::invalid_input("proposed CLI session token is already in use"),
        ),
    }
}

pub enum CliSessionRevokeDecision {
    Expired,
    Revoke,
    RevokeForReuse,
}

pub fn decide_cli_session_revoke(
    expires_at_unix: u64,
    presented: PresentedCliSessionToken,
    now: u64,
) -> CliSessionRevokeDecision {
    if now >= expires_at_unix {
        return CliSessionRevokeDecision::Expired;
    }
    match presented {
        PresentedCliSessionToken::Retired { retired_at_unix }
            if now >= retired_at_unix.saturating_add(CLI_SESSION_RETIRED_TOKEN_GRACE_SECS) =>
        {
            CliSessionRevokeDecision::RevokeForReuse
        }
        PresentedCliSessionToken::Current | PresentedCliSessionToken::Retired { .. } => {
            CliSessionRevokeDecision::Revoke
        }
    }
}

#[cfg(test)]
mod tests;
