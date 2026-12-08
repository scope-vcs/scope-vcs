use crate::after_commit::{AfterCommit, Wakeup};
use crate::{
    background_work::{BackgroundLoop, BackgroundWork, Cadence, Readiness},
    error::ApiError,
    git::request_refs::with_request_revision_store_repo,
    repo_events::RepoChangeReason,
    state::AppState,
    use_cases::{
        request_inspection_policy::MAX_REQUEST_INSPECTION_PATHS,
        request_revision_inspection::{
            ChangePairing,
            diff_stream::{
                BoundedNulField, read_nul_field_bounded, read_numstat_record, stream_request_diff,
                whole_file_line_counts,
            },
            request_comparison_base_oid,
        },
    },
};
use scope_domain::{
    policy::ScopePath,
    repository::{RepoLifecycleState, RepositoryIncarnation, access::RepositoryAccessContext},
    requests::{
        DiffStat, FileDiffStat, FileLineChanges, RenameSource, Request, RequestComparison,
        RequestRevision, RevisionDiffStat, RevisionDiffStatBuilder,
    },
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Duration,
};

const BACKFILL_BATCH_SIZE: u64 = 16;
const BACKFILL_SWEEP_INTERVAL: Duration = Duration::from_secs(10 * 60);

#[tracing::instrument(skip_all)]
pub(crate) async fn readable_request_diff_stats(
    state: &AppState,
    repository: &RepositoryAccessContext,
    request_ids: &[String],
) -> Result<BTreeMap<String, DiffStat>, ApiError> {
    let requests = state.metadata.requests();
    if repository.access.reads_full_view(&repository.views) {
        return Ok(requests.current_request_diff_totals(request_ids).await?);
    }
    let recorded = requests.current_request_diff_stats(request_ids).await?;
    if recorded.is_empty() {
        return Ok(BTreeMap::new());
    }
    let paths = recorded
        .values()
        .filter_map(RevisionDiffStat::files)
        .flatten()
        .flat_map(FileDiffStat::paths)
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let repositories = state.metadata.repositories();
    let read_policy = repositories.repository_policy_config(repository).await?;
    let reader = repository.access.required_reader_view()?;
    if repository.record.vcs_backend == scope_domain::repository::VcsBackend::Native {
        let config = &read_policy.repo_config;
        return Ok(readable(recorded, |path| {
            repository
                .views
                .shows(reader, path, &config.label_for_path(path))
        }));
    }
    let history = repositories
        .repository_path_history(
            &repository.incarnation(),
            repository.record.content_version,
            &paths,
        )
        .await?;
    let policy =
        read_policy
            .policy
            .for_request_paths(&read_policy.repo_config, &history, reader, &paths);
    Ok(readable(recorded, |path| {
        policy.can_read(path, reader, &repository.views)
    }))
}

fn readable(
    recorded: BTreeMap<String, RevisionDiffStat>,
    can_read: impl Fn(&ScopePath) -> bool,
) -> BTreeMap<String, DiffStat> {
    recorded
        .into_iter()
        .filter_map(|(request_id, stat)| Some((request_id, stat.readable_by(&can_read)?)))
        .collect()
}

pub(crate) async fn record_published_revision_diff_stat(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    request: &Request,
    revision: &RequestRevision,
    staging_repo: Option<&Path>,
) {
    match record_revision_diff_stat(state, incarnation, request, revision, staging_repo).await {
        Ok(true) => publish_recorded(state, incarnation, request),
        Ok(false) => {}
        Err(error) => tracing::warn!(
            request_id = %request.id,
            revision_id = %revision.id,
            error = %error.operator_diagnostic(),
            "recording request diff stat failed; the backfill will retry"
        ),
    }
}

async fn record_revision_diff_stat(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    request: &Request,
    revision: &RequestRevision,
    staging_repo: Option<&Path>,
) -> Result<bool, ApiError> {
    let view = request.view.clone();
    let inspect = move |raw_repo: &Path, revision: &RequestRevision| {
        let comparison = RequestComparison::request(revision, view);
        let base_oid = request_comparison_base_oid(raw_repo, &comparison)?
            .ok_or_else(|| ApiError::internal_message("request comparison has no base"))?;
        revision_diff_stat(raw_repo, &base_oid, &comparison.identity().head_oid)
    };
    let stat = if let Some(path) = staging_repo {
        let path = path.to_path_buf();
        let revision = revision.clone();
        crate::git::blocking::run(move || inspect(&path, &revision)).await?
    } else {
        with_request_revision_store_repo(state, incarnation, request, revision, inspect).await?
    };
    Ok(state
        .metadata
        .requests()
        .record_request_revision_diff_stat(&revision.id, &stat)
        .await?)
}

struct CountedRename {
    lines: FileLineChanges,
    old_path: ScopePath,
    path: ScopePath,
}

fn revision_diff_stat(
    raw_repo: &Path,
    base_oid: &str,
    head_oid: &str,
) -> Result<RevisionDiffStat, ApiError> {
    let (mut builder, renames) = stream_request_diff(
        raw_repo,
        &[
            "--literal-pathspecs",
            "diff-tree",
            "-r",
            "--numstat",
            "-z",
            ChangePairing::Renames.git_arg(),
            base_oid,
            head_oid,
            "--",
        ],
        None,
        "counting request revision lines",
        move |mut reader| {
            let mut builder = RevisionDiffStatBuilder::new(MAX_REQUEST_INSPECTION_PATHS);
            let mut renames = Vec::new();
            while let Some(field) = read_nul_field_bounded(&mut reader)? {
                let (lines, old_path, path) = read_numstat_record(field, &mut reader)?;
                let listable = builder.listing_room() > renames.len();
                match (old_path.as_ref().map(listed_path), listed_path(&path)) {
                    (None, Some(path)) if listable => builder.add(FileDiffStat {
                        path,
                        lines,
                        renamed_from: None,
                    }),
                    (Some(Some(old_path)), Some(path)) if listable => {
                        renames.push(CountedRename {
                            lines,
                            old_path,
                            path,
                        });
                    }
                    _ => builder.add_unlisted(lines),
                }
            }
            Ok((builder, renames))
        },
    )?;
    if builder.listing_room() < renames.len() {
        for rename in renames {
            builder.add_unlisted(rename.lines);
        }
        return Ok(builder.finish());
    }
    let git_path = |path: &ScopePath| path.as_str().trim_start_matches('/').as_bytes().to_vec();
    let mut whole_lines = whole_file_line_counts(
        raw_repo,
        &[base_oid, head_oid],
        renames
            .iter()
            .flat_map(|rename| [&rename.old_path, &rename.path])
            .map(git_path)
            .collect(),
    )?;
    for rename in renames {
        builder.add(FileDiffStat {
            renamed_from: Some(RenameSource {
                old_file: whole_lines.take(&git_path(&rename.old_path))?,
                new_file: whole_lines.take(&git_path(&rename.path))?,
                path: rename.old_path,
            }),
            path: rename.path,
            lines: rename.lines,
        });
    }
    Ok(builder.finish())
}

fn listed_path(path: &BoundedNulField) -> Option<ScopePath> {
    (!path.truncated)
        .then(|| std::str::from_utf8(&path.bytes).ok())
        .flatten()
        .and_then(|path| ScopePath::parse(format!("/{path}")).ok())
}

fn publish_recorded(state: &AppState, incarnation: &RepositoryIncarnation, request: &Request) {
    state.after_commit([
        AfterCommit::request_summary(incarnation, RepoChangeReason::RequestRevised),
        AfterCommit::request_state(incarnation, request),
    ]);
}

#[derive(Clone, Default)]
pub(crate) struct DiffStatBackfillCursor {
    after_id: Option<String>,
}

impl BackgroundWork {
    pub(crate) fn start_request_diff_stat_backfill(&mut self) {
        self.spawn_with_progress(
            BackgroundLoop {
                name: "request diff stat backfill",
                cadence: Cadence::AfterPass {
                    delay: BACKFILL_SWEEP_INTERVAL,
                    wakeup: Some(Wakeup::RequestDiffStats),
                },
                readiness: Readiness::SchemaRequired,
            },
            DiffStatBackfillCursor::default(),
            |state, mut cursor| async move {
                let result = backfill_request_diff_stats(&state, &mut cursor)
                    .await
                    .map(drop);
                (cursor, result)
            },
        );
    }
}

pub(crate) async fn backfill_request_diff_stats(
    state: &AppState,
    cursor: &mut DiffStatBackfillCursor,
) -> Result<usize, ApiError> {
    let requests = state
        .metadata
        .requests()
        .requests_missing_current_diff_stat(cursor.after_id.as_deref(), BACKFILL_BATCH_SIZE)
        .await?;
    cursor.after_id = if requests.len() as u64 == BACKFILL_BATCH_SIZE {
        state.after_commit([AfterCommit::Wake(Wakeup::RequestDiffStats)]);
        requests.last().map(|request| request.id.clone())
    } else {
        None
    };
    let mut recorded = 0;
    for request in requests {
        match record_current_revision_diff_stat(state, &request).await {
            Ok(true) => recorded += 1,
            Ok(false) => {}
            Err(error) => tracing::warn!(
                request_id = %request.id,
                error = %error.operator_diagnostic(),
                "backfilling request diff stat failed"
            ),
        }
    }
    Ok(recorded)
}

async fn record_current_revision_diff_stat(
    state: &AppState,
    request: &Request,
) -> Result<bool, ApiError> {
    let Some(repo) = state
        .metadata
        .repositories()
        .repository_record(&request.repo_id)
        .await?
        .filter(|repo| repo.lifecycle_state == RepoLifecycleState::Ready)
    else {
        return Ok(false);
    };
    let Some(revision) = state
        .metadata
        .requests()
        .latest_request_revision(&request.id)
        .await?
    else {
        return Ok(false);
    };
    let incarnation = repo.incarnation();
    let recorded = record_revision_diff_stat(state, &incarnation, request, &revision, None).await?;
    if recorded {
        publish_recorded(state, &incarnation, request);
    }
    Ok(recorded)
}
