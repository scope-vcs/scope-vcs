use super::{
    ExportedRepo, History, RECENT_COMMITS, RequestTip,
    anchored::{chain_of, export_recorded, query, record_anchors},
    window::export_onto,
};
use crate::{
    error::ApiError,
    state::AppState,
    vcs::{access::NativeRepo, rebuild::ensure_current_policy},
};
use scope_postgres::db::NativeAnchorQuery;

const MAX_HISTORY_COMMITS: usize = 4096;

pub(in crate::vcs) async fn export_full_history(
    state: &AppState,
    repo: &NativeRepo,
    tips: &[RequestTip],
    haves: &[String],
) -> Result<ExportedRepo, ApiError> {
    for _ in 0..2 {
        let Some(mut exported) = longest_history(state, repo, tips).await? else {
            break;
        };
        if !record_anchors(state, repo.git_anchor_target(), &exported).await? {
            state.main_trees.remember(repo, &mut exported);
            return Ok(exported);
        }
    }
    export_recorded(state, repo, tips, History::Recent(haves)).await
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
        let request = (tips, &found, History::Recent(&[]));
        match export_onto(state, repo, target, request).await? {
            Some(exported)
                if exported.shortened
                    || [chain.first(), chain.last()]
                        .into_iter()
                        .flatten()
                        .all(|end| exported.commit_seqs.contains_key(&end.commit.oid)) =>
            {
                return Ok(Some(exported));
            }
            _ => {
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
