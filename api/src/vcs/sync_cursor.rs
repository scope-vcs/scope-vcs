use super::access::NativeRepo;
use crate::{error::ApiError, state::AppState};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use scope_postgres::db::NativeCheckoutSnapshot;
use scope_vcs::ChangeId;
use sha2::Sha256;

pub(super) fn pin(
    state: &AppState,
    repo: &NativeRepo,
    snapshot: &mut NativeCheckoutSnapshot,
    previous: Option<&str>,
) -> Result<String, ApiError> {
    let invalid = || {
        ApiError::conflict(
            "native sync snapshot expired or invalid, retry from the original checkout",
        )
    };
    let scope = serde_json::to_vec(&(
        "scope/native-sync/v1",
        &repo.repo_id,
        &repo.incarnation_id,
        &repo.view,
        &repo.policy_digest,
        snapshot
            .heads
            .iter()
            .map(|(zone, head)| (zone, head.history_floor_seq))
            .collect::<Vec<_>>(),
    ))
    .map_err(ApiError::internal)?;
    let mut mac =
        Hmac::<Sha256>::new_from_slice(&state.cursor_signing_key).map_err(ApiError::internal)?;
    mac.update(&scope);
    if let Some(token) = previous {
        let (payload, tag) = token.split_once('.').ok_or_else(invalid)?;
        mac.update(payload.as_bytes());
        mac.verify_slice(&URL_SAFE_NO_PAD.decode(tag).map_err(|_| invalid())?)
            .map_err(|_| invalid())?;
        let (heads, change_id): (Vec<u64>, Option<ChangeId>) =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).map_err(|_| invalid())?)
                .map_err(|_| invalid())?;
        if heads.len() != snapshot.heads.len() {
            return Err(invalid());
        }
        for (head, target) in snapshot.heads.values_mut().zip(heads) {
            if !(head.history_floor_seq..=head.head_seq).contains(&target) {
                return Err(invalid());
            }
            head.head_seq = target;
        }
        snapshot.change_id = change_id;
        return Ok(token.to_string());
    }
    let heads = snapshot
        .heads
        .values()
        .map(|head| head.head_seq)
        .collect::<Vec<_>>();
    let payload = URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(&(heads, snapshot.change_id)).map_err(ApiError::internal)?);
    mac.update(payload.as_bytes());
    Ok(format!(
        "{payload}.{}",
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    ))
}
