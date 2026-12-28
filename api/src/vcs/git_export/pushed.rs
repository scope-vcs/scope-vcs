use super::{
    Edit, ExportedRepo, RequestTip, fast_import,
    plan::{edit, visible_edits},
    tip_index::{self, TipParents},
};
use crate::{error::ApiError, state::AppState, vcs::access::NativeRepo};
use scope_domain::policy::ScopePath;
use scope_vcs::{DeltaOp, ObjectId, ZoneEntry};
use std::collections::{BTreeMap, BTreeSet};

type Edited = BTreeMap<ScopePath, Option<ZoneEntry>>;

pub(crate) struct PushedTree {
    edited: Edited,
    tree: String,
}

impl PushedTree {
    pub(super) fn known(edits: Vec<Edit>, tree: String) -> Self {
        Self {
            edited: by_path(edits),
            tree,
        }
    }
}

fn by_path(edits: Vec<Edit>) -> Edited {
    edits.into_iter().collect()
}

pub(crate) async fn pushed_tree(
    state: &AppState,
    exported: &ExportedRepo,
    parent_oid: &str,
    (ops, git_blobs): (Vec<DeltaOp>, BTreeMap<ObjectId, String>),
) -> Result<PushedTree, ApiError> {
    let (path, parent_oid) = (exported.repo.clone(), parent_oid.to_string());
    let timeout = state.runtime_budgets.git_command_timeout();
    crate::git::run_blocking(move || {
        let edits = ops.iter().map(edit).collect::<Vec<_>>();
        let edited = by_path(edits.clone());
        let tree = fast_import::tree_onto(&path, parent_oid, (edits, &git_blobs), timeout)?;
        Ok(PushedTree { edited, tree })
    })
    .await
}

pub(in crate::vcs) async fn remember_pushed(
    state: &AppState,
    repo: &NativeRepo,
    tip: &RequestTip,
    (parent_oid, pushed): (&str, PushedTree),
) -> Result<(), ApiError> {
    let edits = visible_edits(repo, &tip.revision.zone_ops);
    let onto_main = tip.parent.is_none();
    if (onto_main && !tip.revision.base_ops.is_empty()) || by_path(edits) != pushed.edited {
        return Ok(());
    }
    let handles = state
        .metadata
        .auth()
        .users_by_ids(BTreeSet::from([tip.author_id.clone()]))
        .await?
        .into_iter()
        .map(|(id, user)| (id, user.handle))
        .collect::<BTreeMap<_, _>>();
    let parents = TipParents {
        repo,
        handles: &handles,
        base_oids: &BTreeMap::new(),
    };
    let commit = parents.commit(tip, parent_oid, &pushed.tree);
    tip_index::remember(state, &parents, vec![(tip, commit)]).await;
    Ok(())
}
