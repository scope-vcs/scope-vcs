use super::{StoredCliSession, TokenSlot, checked_status, remove_if_present};
use crate::unix_now;
use anyhow::Context;
use std::fs;

const FRESH_SECS: u64 = 10 * 60;

pub(crate) fn git_session_token(credentials: &StoredCliSession) -> anyhow::Result<Option<String>> {
    let Some(token) = credentials.stored_token()? else {
        return Ok(None);
    };
    if credentials.recently_validated(&token) {
        return Ok(Some(token));
    }
    let validated_at = unix_now();
    let Some(status) = checked_status(credentials, &token)? else {
        return Ok(None);
    };
    if !status.token_rotation_due {
        credentials.record_validation(&token, validated_at).ok();
    }
    credentials.current_token().map(Some)
}

impl StoredCliSession {
    pub(crate) fn revalidate_rejected(&self, token: &str) -> anyhow::Result<()> {
        if self.tokens.read(TokenSlot::Current)?.as_deref() == Some(token) {
            self.forget_validation()?;
        }
        Ok(())
    }

    fn recently_validated(&self, token: &str) -> bool {
        let Ok(path) = self.tokens.validation_path() else {
            return false;
        };
        let Ok(recorded) = fs::read_to_string(path) else {
            return false;
        };
        recorded
            .split_once(' ')
            .filter(|(_, key)| *key == self.validation_key(token))
            .and_then(|(validated_at, _)| validated_at.parse().ok())
            .and_then(|validated_at| unix_now().checked_sub(validated_at))
            .is_some_and(|age| age < FRESH_SECS)
    }

    fn record_validation(&self, token: &str, validated_at: u64) -> anyhow::Result<()> {
        let path = self.tokens.validation_path()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let recorded = format!("{validated_at} {}", self.validation_key(token));
        crate::atomic_file::write_atomic(&path, recorded.as_bytes(), true, |_| {
            "record Scope CLI session validation".to_string()
        })
    }

    pub(super) fn forget_validation(&self) -> anyhow::Result<()> {
        remove_if_present(&self.tokens.validation_path()?)
            .context("forget Scope CLI session validation")
    }

    fn validation_key(&self, token: &str) -> String {
        blake3::hash(format!("scope-git-validation\0{}\0{token}", self.api_url).as_bytes())
            .to_hex()
            .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{
        SessionTokenSlots,
        tests::{MemorySlots, STATUS_DUE, answer, bearer_of, process, proposed_in, serve},
    };
    use std::sync::Arc;

    const STATUS_VALID: &str = r#"{"user":{"id":"usr","handle":"owner","email":"owner@example.test","email_verified":true},"token_rotation_due":false}"#;

    fn git_token(session: &StoredCliSession) -> String {
        git_session_token(session).unwrap().unwrap()
    }

    #[test]
    fn git_reuses_a_recent_validation_without_a_request_or_extending_it() {
        let slots = MemorySlots::holding("scope_cli_current");
        let session = process("http://127.0.0.1:9", &slots);
        let nearly_stale = unix_now() - (FRESH_SECS - 60);
        session
            .record_validation("scope_cli_current", nearly_stale)
            .unwrap();
        let path = slots.validation_path().unwrap();
        let recorded = fs::read_to_string(&path).unwrap();

        assert_eq!(git_token(&session), "scope_cli_current");
        assert_eq!(fs::read_to_string(&path).unwrap(), recorded);
        assert!(!recorded.contains("scope_cli_current"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn git_revalidates_unless_the_recorded_validation_is_recent_and_for_this_token_and_api() {
        type Record = fn(&StoredCliSession, &Arc<MemorySlots>);
        let records: [(&str, Record); 5] = [
            ("expired", |session, _| {
                let expired = unix_now() - FRESH_SECS;
                session
                    .record_validation("scope_cli_current", expired)
                    .unwrap();
            }),
            ("future", |session, _| {
                session
                    .record_validation("scope_cli_current", unix_now() + 60)
                    .unwrap();
            }),
            ("corrupt", |_, slots| {
                fs::write(slots.validation_path().unwrap(), [0xff, b' ', 0]).unwrap();
            }),
            ("another token", |session, _| {
                session
                    .record_validation("scope_cli_other", unix_now())
                    .unwrap();
            }),
            ("another API", |_, slots| {
                process("https://api.other.example", slots)
                    .record_validation("scope_cli_current", unix_now())
                    .unwrap();
            }),
        ];
        for (case, record) in records {
            let (api_url, server) = serve(vec![answer(200, STATUS_VALID)]);
            let slots = MemorySlots::holding("scope_cli_current");
            let session = process(&api_url, &slots);
            record(&session, &slots);
            assert!(!session.recently_validated("scope_cli_current"), "{case}");
            assert_eq!(git_token(&session), "scope_cli_current", "{case}");
            assert_eq!(server.join().unwrap().len(), 1, "{case}");
            assert_eq!(git_token(&session), "scope_cli_current", "{case}");
        }
    }

    #[test]
    fn git_still_gets_the_token_when_the_validation_cannot_be_recorded() {
        let (api_url, server) = serve(vec![answer(200, STATUS_VALID)]);
        let slots = MemorySlots::holding("scope_cli_current");
        fs::create_dir(slots.validation_path().unwrap()).unwrap();
        assert_eq!(git_token(&process(&api_url, &slots)), "scope_cli_current");
        server.join().unwrap();
    }

    #[test]
    fn git_settles_a_pending_rotation_despite_a_recent_validation() {
        let (api_url, server) = serve(vec![answer(200, STATUS_VALID), answer(200, STATUS_VALID)]);
        let slots = MemorySlots::holding("scope_cli_old");
        let session = process(&api_url, &slots);
        session
            .record_validation("scope_cli_old", unix_now())
            .unwrap();
        slots
            .write(TokenSlot::Pending, "scope_cli_proposed")
            .unwrap();
        assert_eq!(git_token(&session), "scope_cli_proposed");
        assert_eq!(slots.held(), (Some("scope_cli_proposed".into()), None));
        for request in server.join().unwrap() {
            assert_eq!(bearer_of(&request), "scope_cli_proposed");
        }
    }

    #[test]
    fn git_rotates_a_due_token_and_validates_its_replacement() {
        let (api_url, server) = serve(vec![
            answer(200, STATUS_DUE),
            answer(204, ""),
            answer(200, STATUS_VALID),
        ]);
        let slots = MemorySlots::holding("scope_cli_old");
        let session = process(&api_url, &slots);
        let rotated = git_token(&session);
        assert_eq!(slots.held(), (Some(rotated.clone()), None));
        assert_eq!(git_token(&session), rotated);
        let requests = server.join().unwrap();
        assert_eq!(proposed_in(&requests[1]), rotated);
        assert_eq!(bearer_of(&requests[2]), rotated);
        assert_eq!(git_token(&session), rotated);
    }

    #[test]
    fn a_validation_finishing_after_a_new_sign_in_does_not_vouch_for_the_new_token() {
        let slots = MemorySlots::holding("scope_cli_old");
        let other = process("http://127.0.0.1:9", &slots);
        let (api_url, server) = serve(vec![
            Box::new(move || {
                other.sign_in("scope_cli_new").unwrap();
                Some((200, STATUS_VALID))
            }),
            answer(200, STATUS_VALID),
        ]);
        let session = process(&api_url, &slots);
        assert_eq!(git_token(&session), "scope_cli_new");
        assert_eq!(git_token(&session), "scope_cli_new");
        assert_eq!(bearer_of(&server.join().unwrap()[1]), "scope_cli_new");
    }

    #[test]
    fn only_rejecting_the_current_token_makes_git_revalidate_and_the_token_is_kept() {
        let slots = MemorySlots::holding("scope_cli_current");
        let session = process("http://127.0.0.1:9", &slots);
        session
            .record_validation("scope_cli_current", unix_now())
            .unwrap();
        session.revalidate_rejected("scope_cli_replaced").unwrap();
        assert!(session.recently_validated("scope_cli_current"));
        session.revalidate_rejected("scope_cli_current").unwrap();
        assert!(!session.recently_validated("scope_cli_current"));
        assert!(session.holds_token().unwrap());
    }
}
