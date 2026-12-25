use super::{
    ExportedRepo, RECENT_COMMITS, RequestTip,
    anchored::{chain_of, export_onto, export_recorded, query, record_anchors},
};
use crate::{
    error::ApiError,
    state::AppState,
    vcs::{access::NativeRepo, rebuild::ensure_current_policy},
};
use axum::http::StatusCode;
use scope_postgres::db::NativeAnchorQuery;

const MAX_HISTORY_COMMITS: usize = 4096;

pub(in crate::vcs) async fn export_full_history(
    state: &AppState,
    repo: &NativeRepo,
    tips: &[RequestTip],
    haves: &[String],
) -> Result<ExportedRepo, ApiError> {
    for _ in 0..2 {
        let Some(exported) = longest_history(state, repo, tips).await? else {
            break;
        };
        if !record_anchors(state, repo.git_anchor_target(), &exported).await? {
            return Ok(exported);
        }
    }
    export_recorded(state, repo, tips, Some(haves)).await
}

async fn longest_history(
    state: &AppState,
    repo: &NativeRepo,
    tips: &[RequestTip],
) -> Result<Option<ExportedRepo>, ApiError> {
    ensure_current_policy(state, repo).await?;
    let target = repo.git_anchor_target();
    let bases = tips
        .iter()
        .map(|tip| tip.base().clone())
        .collect::<Vec<_>>();
    let everything = NativeAnchorQuery {
        window: MAX_HISTORY_COMMITS,
        ..query(target.scope, &bases, &[])
    };
    let store = state.metadata.native_vcs();
    let mut found = store.git_anchors(target, everything).await?;
    loop {
        let chain = chain_of(&found.chain);
        if chain.len() <= RECENT_COMMITS {
            return Ok(None);
        }
        match export_onto(state, repo, target, (tips, &found)).await {
            Ok(Some(exported))
                if [chain.first(), chain.last()]
                    .into_iter()
                    .flatten()
                    .all(|end| exported.commit_seqs.contains_key(&end.commit.oid)) =>
            {
                return Ok(Some(exported));
            }
            Err(error) if error.status() != StatusCode::PAYLOAD_TOO_LARGE => return Err(error),
            Ok(_) | Err(_) => {
                tracing::warn!(
                    view = %repo.view,
                    commits = chain.len(),
                    "this much Git history cannot be exported at once; trying half"
                );
                found.chain.truncate(found.chain.len() / 2);
            }
        }
    }
}
