use super::{
    Anchor, ExportedRepo, History, PushListing, RequestTip, ZoneSeqs, export_recorded, fast_import,
    list_push_refs, plan::is_pruned, refs_conflict, starts::current_floors,
};
use crate::{error::ApiError, state::AppState, vcs::access::NativeRepo};
use scope_domain::git_commit::pruned_revision_commit;
use std::collections::BTreeMap;

struct Offered {
    git_ref: String,
    request_id: String,
    revision_id: String,
    head_oid: String,
    base: ZoneSeqs,
}

fn offered(tips: &[RequestTip]) -> Vec<Offered> {
    tips.iter()
        .map(|tip| Offered {
            git_ref: tip.git_ref.clone(),
            request_id: tip.revision.request_id.clone(),
            revision_id: tip.revision.revision_id.clone(),
            head_oid: tip.revision.head_oid.clone(),
            base: tip.base().clone(),
        })
        .collect()
}

fn placeholder(revision: &Offered) -> Anchor {
    let object = pruned_revision_commit(&revision.head_oid);
    let oid = hex::encode(fast_import::object_oid("commit", object.as_bytes()));
    Anchor { oid, object }
}

async fn pruned(
    state: &AppState,
    repo: &NativeRepo,
    mut offered: Vec<Offered>,
    listed: &BTreeMap<String, String>,
) -> Result<Vec<Offered>, ApiError> {
    offered.retain(|tip| !listed.contains_key(&tip.git_ref));
    if offered.is_empty() {
        return Ok(offered);
    }
    let floors = current_floors(state, repo).await?;
    let mut taken = listed.keys().cloned().collect::<Vec<_>>();
    offered.retain(|tip| {
        let free = is_pruned(repo, &floors, &tip.base)
            && !taken.iter().any(|kept| refs_conflict(kept, &tip.git_ref));
        if free {
            taken.push(tip.git_ref.clone());
        }
        free
    });
    Ok(offered)
}

async fn with_pruned(
    state: &AppState,
    repo: &NativeRepo,
    offered: Vec<Offered>,
    mut exported: ExportedRepo,
) -> Result<ExportedRepo, ApiError> {
    let pruned = pruned(state, repo, offered, &exported.ref_heads).await?;
    if pruned.is_empty() {
        return Ok(exported);
    }
    crate::git::run_blocking(move || {
        let refs = pruned
            .iter()
            .map(|tip| (tip.git_ref.clone(), placeholder(tip)))
            .collect::<BTreeMap<_, _>>();
        fast_import::write_commits(&exported.repo, refs.values())?;
        fast_import::write_refs(&exported.repo, &refs)?;
        exported.pruned_tips = pruned
            .into_iter()
            .map(|tip| (tip.request_id, tip.revision_id))
            .collect();
        Ok(exported)
    })
    .await
}

pub(in crate::vcs) async fn export_for_push(
    state: &AppState,
    repo: &NativeRepo,
    tips: &[RequestTip],
    haves: &[String],
) -> Result<ExportedRepo, ApiError> {
    let exported = export_recorded(state, repo, tips, History::Recent(haves)).await?;
    with_pruned(state, repo, offered(tips), exported).await
}

pub(in crate::vcs) async fn list_for_push(
    state: &AppState,
    repo: &NativeRepo,
    tips: Vec<RequestTip>,
) -> Result<PushListing, ApiError> {
    let offered = offered(&tips);
    Ok(match list_push_refs(state, repo, tips).await? {
        PushListing::Exported(exported) => {
            let exported = with_pruned(state, repo, offered, *exported).await?;
            PushListing::Exported(Box::new(exported))
        }
        PushListing::Current { mut refs, shallow } => {
            for tip in pruned(state, repo, offered, &refs).await? {
                let oid = placeholder(&tip).oid;
                refs.insert(tip.git_ref, oid);
            }
            PushListing::Current { refs, shallow }
        }
    })
}
