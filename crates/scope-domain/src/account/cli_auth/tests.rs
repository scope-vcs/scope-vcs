use super::*;
use crate::error::DomainErrorKind;

const ISSUED: u64 = 1_000_000;

fn session() -> CliSessionState {
    CliSessionState {
        expires_at_unix: ISSUED + CLI_SESSION_IDLE_EXPIRY_SECS,
        revoked: false,
        user_id: "user".into(),
        token_issued_at_unix: ISSUED,
    }
}

fn retired_at(retired_at_unix: u64) -> PresentedCliSessionToken {
    PresentedCliSessionToken::Retired { retired_at_unix }
}

#[test]
fn a_current_token_is_due_for_rotation_once_it_is_a_day_old() {
    for (now, due) in [
        (ISSUED + CLI_SESSION_TOKEN_ROTATION_AGE_SECS - 1, false),
        (ISSUED + CLI_SESSION_TOKEN_ROTATION_AGE_SECS, true),
    ] {
        let decision =
            decide_cli_session_use(session(), PresentedCliSessionToken::Current, now).unwrap();
        assert!(
            matches!(
                decision,
                CliSessionUseDecision::Active {
                    token: ActiveCliSessionToken::Current { rotation_due },
                    valid_until_unix,
                    ..
                } if rotation_due == due && valid_until_unix == session().expires_at_unix
            ),
            "{now}"
        );
    }
}

#[test]
fn a_retired_token_works_only_within_its_grace_window_and_then_revokes_the_session() {
    let retired = ISSUED + 10;
    let within_grace = retired + CLI_SESSION_RETIRED_TOKEN_GRACE_SECS - 1;
    let after_grace = retired + CLI_SESSION_RETIRED_TOKEN_GRACE_SECS;
    assert!(matches!(
        decide_cli_session_use(session(), retired_at(retired), within_grace).unwrap(),
        CliSessionUseDecision::Active {
            token: ActiveCliSessionToken::Superseded,
            valid_until_unix,
            ..
        } if valid_until_unix == after_grace
    ));
    assert!(matches!(
        decide_cli_session_use(session(), retired_at(retired), after_grace).unwrap(),
        CliSessionUseDecision::RevokeForReuse
    ));
    assert!(matches!(
        decide_cli_session_rotation(
            session(),
            retired_at(retired),
            ProposedCliSessionTokenUse::CurrentForThisSession,
            after_grace
        )
        .unwrap(),
        CliSessionRotationDecision::RevokeForReuse
    ));
    assert!(matches!(
        decide_cli_session_revoke(session().expires_at_unix, retired_at(retired), after_grace),
        CliSessionRevokeDecision::RevokeForReuse
    ));
}

#[test]
fn rotation_extends_expiry_from_now_and_repeats_only_for_the_token_it_installed() {
    let now = ISSUED + CLI_SESSION_IDLE_EXPIRY_SECS - 1;
    let rotate =
        |presented, proposed| decide_cli_session_rotation(session(), presented, proposed, now);
    assert!(matches!(
        rotate(PresentedCliSessionToken::Current, ProposedCliSessionTokenUse::Unused).unwrap(),
        CliSessionRotationDecision::Rotate { expires_at_unix, .. }
            if expires_at_unix == now + CLI_SESSION_IDLE_EXPIRY_SECS
    ));
    assert!(matches!(
        rotate(retired_at(now - 1), ProposedCliSessionTokenUse::CurrentForThisSession).unwrap(),
        CliSessionRotationDecision::AlreadyRotated { expires_at_unix, .. }
            if expires_at_unix == session().expires_at_unix
    ));
    for (presented, proposed, kind) in [
        (
            retired_at(now - 1),
            ProposedCliSessionTokenUse::Unused,
            DomainErrorKind::Conflict,
        ),
        (
            retired_at(now - 1),
            ProposedCliSessionTokenUse::Taken,
            DomainErrorKind::InvalidInput,
        ),
        (
            PresentedCliSessionToken::Current,
            ProposedCliSessionTokenUse::Taken,
            DomainErrorKind::InvalidInput,
        ),
        (
            PresentedCliSessionToken::Current,
            ProposedCliSessionTokenUse::CurrentForThisSession,
            DomainErrorKind::InvalidInput,
        ),
    ] {
        assert_eq!(rotate(presented, proposed).err().unwrap().kind, kind);
    }
}

#[test]
fn a_proposed_session_token_must_have_the_issued_prefix_and_strength() {
    let issued = CliSessionSecret::from_random_bytes([0xab; CLI_SESSION_TOKEN_SECRET_BYTES]);
    assert_eq!(CliSessionSecret::parse(issued.as_str()).unwrap(), issued);
    let secret = "ab".repeat(CLI_SESSION_TOKEN_SECRET_BYTES);
    for malformed in [
        format!("scope_push_{secret}"),
        format!("scope_cli_{}", &secret[1..]),
        format!("scope_cli_{secret}0"),
        format!("scope_cli_{}", secret.to_uppercase()),
        format!("scope_cli_{}g", &secret[1..]),
    ] {
        assert_eq!(
            CliSessionSecret::parse(&malformed).err().unwrap().kind,
            DomainErrorKind::InvalidInput,
            "{malformed}"
        );
    }
}
