use super::{
    access::NativeRepo,
    rebuild,
    revisions::{applied, ensure_base_retained},
    web::rendered,
};
use crate::{
    error::ApiError,
    http::responses::{RepoFileContentResponse, RepoFileResponse},
    state::AppState,
    use_cases::request_inspection_policy::MAX_REQUEST_INSPECTION_PATHS,
};
use scope_domain::{
    policy::ScopePath,
    requests::{Request, RequestRevision},
    views::{ViewId, ZoneId},
};
use scope_postgres::db::RepositoryReadPolicy;
use scope_vcs::ZoneEntry;
use std::collections::BTreeMap;

type Tree = BTreeMap<ScopePath, (ZoneId, ZoneEntry)>;
type Reading<'a> = (&'a ViewId, &'a Request, &'a RequestRevision);

async fn tree(
    state: &AppState,
    policy: &RepositoryReadPolicy,
    (reader, request, revision): Reading<'_>,
    only: Option<&ScopePath>,
) -> Result<(NativeRepo, Tree), ApiError> {
    let record = &policy.context.record;
    let config = &policy.repo_config;
    let repo = NativeRepo::new(
        record.id.clone(),
        record.incarnation_id.clone(),
        config.clone(),
        reader,
    );
    rebuild::ensure_current_policy(state, &repo).await?;
    let store = state.metadata.native_vcs();
    let native = store
        .request_revision(&request.id, &revision.id)
        .await?
        .ok_or_else(|| ApiError::not_found("request revision not found"))?;
    let mut tree = Tree::new();
    for (zone, head) in store.zone_heads(&repo.repo_id, &repo.zones).await? {
        let seq = native.base_zone_seqs.get(&zone).copied().unwrap_or(0);
        if seq == 0 {
            continue;
        }
        ensure_base_retained(&zone, seq, &head)?;
        let entries = match only {
            Some(path) => store
                .path_versions_at(&repo.repo_id, &zone, std::slice::from_ref(path), seq)
                .await?
                .into_values()
                .filter_map(|state| state.entry)
                .collect(),
            None => store.zone_entries_at(&repo.repo_id, &zone, seq).await?,
        };
        for entry in entries {
            tree.insert(entry.path.clone(), (zone.clone(), entry));
        }
    }
    for (zone, ops) in [&native.base_ops, &native.zone_ops].into_iter().flatten() {
        for op in ops
            .iter()
            .filter(|op| only.is_none_or(|path| op.path() == path))
        {
            match applied(op) {
                Some(entry) => tree.insert(op.path().clone(), (zone.clone(), entry)),
                None => tree.remove(op.path()),
            };
        }
    }
    let views = &policy.context.views;
    tree.retain(|path, (zone, _)| {
        views.shows(reader, path, zone) && views.shows(reader, path, &config.label_for_path(path))
    });
    Ok((repo, tree))
}

pub(crate) async fn files(
    state: &AppState,
    policy: &RepositoryReadPolicy,
    reading: Reading<'_>,
) -> Result<Vec<RepoFileResponse>, ApiError> {
    let (_, tree) = tree(state, policy, reading, None).await?;
    if tree.len() > MAX_REQUEST_INSPECTION_PATHS {
        return Err(ApiError::infrastructure_unavailable(
            "request tree exceeds its path budget",
        ));
    }
    Ok(tree
        .into_iter()
        .map(|(path, (_, entry))| RepoFileResponse {
            label: policy.repo_config.label_for_path(&path).into(),
            path: path.as_str().to_string(),
            oid: entry.object_id.to_hex(),
            tracked: true,
        })
        .collect())
}

pub(crate) async fn file(
    state: &AppState,
    policy: &RepositoryReadPolicy,
    reading: Reading<'_>,
    path: &ScopePath,
) -> Result<RepoFileContentResponse, ApiError> {
    let (repo, mut tree) = tree(state, policy, reading, Some(path)).await?;
    let (zone, entry) = tree
        .remove(path)
        .ok_or_else(|| ApiError::not_found("file not found"))?;
    Ok(RepoFileContentResponse {
        path: path.as_str().to_string(),
        oid: entry.object_id.to_hex(),
        content: rendered(state, &repo, (&zone, &entry), false).await?,
        label: policy.repo_config.label_for_path(path).into(),
        size_bytes: entry.size_bytes,
    })
}
