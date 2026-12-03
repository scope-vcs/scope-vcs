use crate::{
    error::DomainError,
    repo_config::{HistoryRewriteAction, RepoConfig},
    repository::Repository,
    views::{ViewId, ViewReaders, ViewZones, Views, ViewsTransition, ZoneId},
};
use std::collections::BTreeMap;

pub(super) fn views_transition(
    repo: &Repository,
    next: &RepoConfig,
    open_requests_by_view: &BTreeMap<ViewId, usize>,
) -> Result<Option<ViewsTransition>, DomainError> {
    let before = repo.repo_config.views();
    let after = next.views();
    if (before.zones(), view_shapes(before)) == (after.zones(), view_shapes(after)) {
        return Ok(None);
    }
    for removed in before
        .iter()
        .map(|definition| &definition.id)
        .filter(|id| after.get(id).is_none())
    {
        ensure_view_removable(repo, before, removed, open_requests_by_view)?;
    }
    if before.full() != after.full() {
        return Err(DomainError::conflict(format!(
            "view {} must remain the full view",
            before.display_name(before.full())
        )));
    }
    for removed in before.zones().iter().filter(|zone| !after.has_zone(zone)) {
        ensure_zone_removable(repo, next, before, removed)?;
    }
    Ok(Some(ViewsTransition {
        before: before.clone(),
        after: after.clone(),
    }))
}

fn view_shapes(views: &Views) -> BTreeMap<&ViewId, (&ViewZones, &ViewReaders)> {
    views
        .iter()
        .map(|definition| (&definition.id, (&definition.zones, &definition.readers)))
        .collect()
}

fn ensure_view_removable(
    repo: &Repository,
    before: &Views,
    removed: &ViewId,
    open_requests_by_view: &BTreeMap<ViewId, usize>,
) -> Result<(), DomainError> {
    let refusal = if removed == before.full() {
        Some("it is the full view")
    } else if repo
        .collaboration
        .members
        .iter()
        .any(|member| &member.permissions.view == removed)
    {
        Some("members are still assigned to it")
    } else if open_requests_by_view
        .get(removed)
        .is_some_and(|count| *count > 0)
    {
        Some("requests are still open in it")
    } else {
        None
    };
    match refusal {
        Some(reason) => Err(DomainError::conflict(format!(
            "view {} cannot be removed because {reason}",
            before.display_name(removed)
        ))),
        None => Ok(()),
    }
}

fn ensure_zone_removable(
    repo: &Repository,
    next: &RepoConfig,
    before: &Views,
    removed: &ZoneId,
) -> Result<(), DomainError> {
    let refusal = if repo
        .live_files
        .keys()
        .any(|path| &repo.policy.label(path, before) == removed)
    {
        Some("files are still labelled with it")
    } else if next.files.rules.iter().any(|rule| &rule.zone == removed) {
        Some("a file rule still names it")
    } else if &next.files.default == removed {
        Some("it is still the default zone for new files")
    } else if next.history.rewrites.iter().any(|rewrite| {
        let HistoryRewriteAction::RedactHistory { to } = &rewrite.action;
        to == removed
    }) {
        Some("a history rewrite still targets it")
    } else {
        None
    };
    match refusal {
        Some(reason) => Err(DomainError::conflict(format!(
            "zone {removed} cannot be removed because {reason}"
        ))),
        None => Ok(()),
    }
}
