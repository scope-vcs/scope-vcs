use crate::{
    error::ApiError,
    state::AppState,
    use_cases::request_revision_list::RequestDiffRange,
    vcs::request_reads::{self, AnchorReader},
};
use scope_domain::{
    policy::ScopePath,
    repository::access::RepositoryAccessContext,
    requests::{
        Request, RequestDiscussion, RequestDiscussionAnchor, RequestDiscussionLines,
        RequestLinePosition, RequestRevision, carry_forward_line_range,
    },
};
use scope_postgres::db::RepositoryReadPolicy;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AnchorProjection {
    pub(crate) context_visible: bool,
    pub(crate) latest: Option<LatestAnchorPosition>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LatestAnchorPosition {
    pub(crate) revision_id: String,
    pub(crate) position: RequestLinePosition,
}

impl AnchorProjection {
    const HIDDEN: Self = Self {
        context_visible: false,
        latest: None,
    };
}

pub(crate) type AnchorProjections = BTreeMap<String, AnchorProjection>;

struct PathAnchor {
    discussion_id: String,
    range: RequestDiffRange,
    path: ScopePath,
    carried: Option<RequestDiscussionLines>,
}

struct CarriedAnchor {
    discussion_id: String,
    path: ScopePath,
    lines: RequestDiscussionLines,
    original: Option<Arc<str>>,
}

pub(crate) async fn project_anchors<'a>(
    state: &AppState,
    repo: &RepositoryAccessContext,
    request: &Request,
    through_position: u64,
    discussions: impl IntoIterator<Item = &'a RequestDiscussion>,
) -> AnchorProjections {
    let anchored = discussions
        .into_iter()
        .filter_map(|discussion| Some((discussion.id.as_str(), discussion.anchor.as_ref()?)))
        .collect::<Vec<_>>();
    if anchored.is_empty() {
        return AnchorProjections::new();
    }
    let latest = if anchored.iter().any(|(_, anchor)| anchor.lines.is_some()) {
        latest_revision_through(state, request, through_position).await
    } else {
        None
    };
    let full_view = repo.reads_full_view();
    let latest_id = latest.as_ref().map(|latest| latest.id.as_str());
    let read = anchored
        .iter()
        .filter(|(_, anchor)| match full_view {
            true => anchor.path.is_some() && carried_lines(anchor, latest_id).is_some(),
            false => anchor.path.is_some() || anchor.commit_oid.is_some(),
        })
        .copied()
        .collect::<Vec<_>>();
    let policy = match read.is_empty() {
        true => None,
        false => repository_reader(state, repo, request).await,
    };
    let rounds = match &policy {
        Some(policy) => {
            let anchors = read.iter().map(|(_, anchor)| *anchor).collect::<Vec<_>>();
            let newest = (request, latest.as_ref());
            let opened = AnchorReader::open(state, policy, newest, &anchors).await;
            opened
                .inspect_err(|error| {
                    tracing::warn!(
                        request_id = %request.id,
                        error = ?error,
                        "redacting discussion anchors because the reader has no view"
                    );
                })
                .ok()
        }
        None => None,
    };
    let mut projections = project_through(repo, request, anchored, latest, rounds.as_ref()).await;
    #[cfg(test)]
    if let Ok(Some(change)) = crate::vcs::AFTER_ANCHOR_READS.try_with(std::cell::Cell::take) {
        change.await;
    }
    if let Some(rounds) = &rounds
        && let Err(error) = rounds.ensure_unchanged().await
    {
        tracing::warn!(
            request_id = %request.id,
            error = ?error,
            "redacting discussion anchors because the repository changed while they were read"
        );
        for (discussion_id, _) in read {
            projections.insert(discussion_id.to_string(), AnchorProjection::HIDDEN);
        }
    }
    projections
}

fn carried_lines(
    anchor: &RequestDiscussionAnchor,
    latest_revision_id: Option<&str>,
) -> Option<RequestDiscussionLines> {
    anchor
        .lines
        .filter(|_| latest_revision_id.is_some_and(|latest| latest != anchor.revision_id))
}

async fn project_through(
    repo: &RepositoryAccessContext,
    request: &Request,
    anchored: Vec<(&str, &RequestDiscussionAnchor)>,
    latest: Option<RequestRevision>,
    rounds: Option<&AnchorReader<'_>>,
) -> AnchorProjections {
    let anchors = anchored.iter().map(|(_, anchor)| *anchor);
    let visible_commits = visible_commits(repo, request, rounds, anchors).await;
    let (mut projections, inspections) = plan_inspections(
        anchored,
        &visible_commits,
        latest.as_ref().map(|latest| latest.id.as_str()),
        repo.reads_full_view(),
    );
    if inspections.is_empty() {
        return projections;
    }
    let Some(rounds) = rounds else {
        for anchors in inspections.into_values() {
            for anchor in anchors {
                projections.insert(anchor.discussion_id, AnchorProjection::HIDDEN);
            }
        }
        return projections;
    };
    let mut carried = Vec::new();
    for (revision_id, anchors) in inspections {
        let ids = anchors
            .iter()
            .map(|anchor| anchor.discussion_id.clone())
            .collect::<Vec<_>>();
        match inspect_revision_anchors(rounds, &revision_id, anchors).await {
            Ok(inspected) => {
                for (anchor, original) in inspected {
                    let Some(original) = original else {
                        projections.insert(anchor.discussion_id, AnchorProjection::HIDDEN);
                        continue;
                    };
                    projections.insert(
                        anchor.discussion_id.clone(),
                        AnchorProjection {
                            context_visible: true,
                            latest: None,
                        },
                    );
                    if let Some(lines) = anchor.carried {
                        carried.push(CarriedAnchor {
                            discussion_id: anchor.discussion_id,
                            path: anchor.path,
                            lines,
                            original,
                        });
                    }
                }
            }
            Err(error) => {
                tracing::warn!(
                    request_id = %request.id,
                    revision_id,
                    error = ?error,
                    "redacting discussion path anchors because request revision inspection failed"
                );
                for id in ids {
                    projections.insert(id, AnchorProjection::HIDDEN);
                }
            }
        }
    }
    if let (Some(latest), false) = (latest, carried.is_empty()) {
        match carry_to_latest(rounds, &latest, carried).await {
            Ok(positions) => {
                for (discussion_id, position) in positions {
                    if let Some(projection) = projections.get_mut(&discussion_id) {
                        projection.latest = Some(LatestAnchorPosition {
                            revision_id: latest.id.clone(),
                            position,
                        });
                    }
                }
            }
            Err(error) => tracing::warn!(
                request_id = %request.id,
                revision_id = latest.id,
                error = ?error,
                "omitting discussion anchor latest positions because request revision inspection failed"
            ),
        }
    }
    projections
}

type InspectionPlan = (AnchorProjections, BTreeMap<String, Vec<PathAnchor>>);

fn plan_inspections(
    anchored: Vec<(&str, &RequestDiscussionAnchor)>,
    visible_commits: &BTreeSet<(String, String)>,
    latest_revision_id: Option<&str>,
    full_view: bool,
) -> InspectionPlan {
    let mut projections = AnchorProjections::new();
    let mut inspections = BTreeMap::<String, Vec<PathAnchor>>::new();
    for (discussion_id, anchor) in anchored {
        let commit_visible = anchor.commit_oid.as_ref().is_none_or(|commit_oid| {
            visible_commits.contains(&(anchor.revision_id.clone(), commit_oid.clone()))
        });
        let carried = carried_lines(anchor, latest_revision_id);
        match anchor
            .path
            .as_ref()
            .filter(|_| commit_visible && (!full_view || carried.is_some()))
        {
            Some(path) => inspections
                .entry(anchor.revision_id.clone())
                .or_default()
                .push(PathAnchor {
                    discussion_id: discussion_id.to_string(),
                    range: RequestDiffRange::of_anchor(anchor),
                    path: path.clone(),
                    carried,
                }),
            None => {
                projections.insert(
                    discussion_id.to_string(),
                    AnchorProjection {
                        context_visible: commit_visible,
                        latest: None,
                    },
                );
            }
        }
    }
    (projections, inspections)
}

pub(crate) async fn latest_revision_through(
    state: &AppState,
    request: &Request,
    through_position: u64,
) -> Option<RequestRevision> {
    match state
        .metadata
        .requests()
        .latest_request_revision_through(&request.id, through_position)
        .await
    {
        Ok(revision) => revision,
        Err(error) => {
            tracing::warn!(
                request_id = %request.id,
                error = ?error,
                "omitting latest discussion anchor positions because the latest revision is unavailable"
            );
            None
        }
    }
}

async fn repository_reader(
    state: &AppState,
    repo: &RepositoryAccessContext,
    request: &Request,
) -> Option<RepositoryReadPolicy> {
    match state
        .metadata
        .repositories()
        .repository_policy_config(repo)
        .await
    {
        Ok(policy) => Some(policy),
        Err(error) => {
            tracing::warn!(
                request_id = %request.id,
                error = ?error,
                "redacting discussion path anchors because the repository policy is unavailable"
            );
            None
        }
    }
}

type InspectedAnchor = (PathAnchor, request_reads::AnchorText);

async fn inspect_revision_anchors(
    rounds: &AnchorReader<'_>,
    revision_id: &str,
    anchors: Vec<PathAnchor>,
) -> Result<Vec<InspectedAnchor>, ApiError> {
    let revision = rounds
        .revision(revision_id)
        .await?
        .ok_or_else(|| ApiError::not_found("request revision not found"))?;
    let targets = anchors
        .iter()
        .map(|anchor| {
            (
                &anchor.range,
                &anchor.path,
                anchor.carried.map(|lines| lines.side),
            )
        })
        .collect::<Vec<_>>();
    let texts = rounds.texts(&revision, &targets).await?;
    Ok(anchors.into_iter().zip(texts).collect())
}

async fn carry_to_latest(
    rounds: &AnchorReader<'_>,
    latest: &RequestRevision,
    anchors: Vec<CarriedAnchor>,
) -> Result<Vec<(String, RequestLinePosition)>, ApiError> {
    let range = RequestDiffRange::Request;
    let targets = anchors
        .iter()
        .map(|anchor| (&range, &anchor.path, Some(anchor.lines.side)))
        .collect::<Vec<_>>();
    let texts = rounds.texts(latest, &targets).await?;
    Ok(anchors
        .into_iter()
        .zip(texts)
        .map(|(anchor, newer)| {
            let position = carried_position(anchor.lines, anchor.original, newer);
            (anchor.discussion_id, position)
        })
        .collect())
}

fn carried_position(
    lines: RequestDiscussionLines,
    original: Option<Arc<str>>,
    newer: request_reads::AnchorText,
) -> RequestLinePosition {
    match (original, newer) {
        (Some(original), Some(newer)) => {
            carry_forward_line_range(lines.range, &original, newer.as_deref())
        }
        _ => RequestLinePosition::Outdated,
    }
}

async fn visible_commits<'a>(
    repo: &RepositoryAccessContext,
    request: &Request,
    rounds: Option<&AnchorReader<'_>>,
    anchors: impl IntoIterator<Item = &'a RequestDiscussionAnchor>,
) -> BTreeSet<(String, String)> {
    let commits_by_revision = anchored_commits_by_revision(anchors);
    if commits_by_revision.is_empty() {
        return BTreeSet::new();
    }
    if repo.reads_full_view() {
        return flatten(commits_by_revision);
    }
    let Some(rounds) = rounds else {
        return BTreeSet::new();
    };
    let mut visible = BTreeSet::new();
    for (revision_id, commit_oids) in commits_by_revision {
        let result = visible_commits_in_revision(rounds, &revision_id, commit_oids).await;
        match result {
            Ok(commit_oids) => visible.extend(
                commit_oids
                    .into_iter()
                    .map(|commit_oid| (revision_id.clone(), commit_oid)),
            ),
            Err(error) => tracing::warn!(
                request_id = %request.id,
                revision_id,
                error = ?error,
                "redacting discussion anchors because request revision inspection failed"
            ),
        }
    }
    visible
}

fn anchored_commits_by_revision<'a>(
    anchors: impl IntoIterator<Item = &'a RequestDiscussionAnchor>,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut commits_by_revision = BTreeMap::<String, BTreeSet<String>>::new();
    for anchor in anchors {
        if let Some(commit_oid) = &anchor.commit_oid {
            commits_by_revision
                .entry(anchor.revision_id.clone())
                .or_default()
                .insert(commit_oid.clone());
        }
    }
    commits_by_revision
}

fn flatten(commits_by_revision: BTreeMap<String, BTreeSet<String>>) -> BTreeSet<(String, String)> {
    commits_by_revision
        .into_iter()
        .flat_map(|(revision_id, commit_oids)| {
            commit_oids
                .into_iter()
                .map(move |commit_oid| (revision_id.clone(), commit_oid))
        })
        .collect()
}

async fn visible_commits_in_revision(
    rounds: &AnchorReader<'_>,
    revision_id: &str,
    commit_oids: BTreeSet<String>,
) -> Result<BTreeSet<String>, ApiError> {
    let Some(revision) = rounds.revision(revision_id).await? else {
        return Ok(BTreeSet::new());
    };
    let mut visible = BTreeSet::new();
    for commit_oid in commit_oids {
        if rounds.commit_visible(&revision, &commit_oid).await? {
            visible.insert(commit_oid);
        }
    }
    Ok(visible)
}
