use super::*;
use crate::api::ApiSession;
use crate::api::{RequestFileDiffParams, RevisionFiles, request_file_diff, request_revisions};
use crate::display::terminal_text;
use args::{RequestCheckoutArgs, RequestCiArgs, RequestDiffArgs};
use scope_api_contract::{
    CommitFileResponse, GitOid, RequestComparisonMode, RequestRevisionInspectionState,
    ReviewFileDiffResponse,
};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

pub(super) fn checkout_request(
    git_repo: &GitRepo,
    api: ApiSession<'_>,
    args: RequestCheckoutArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    let (context, _, detail) = load_exact_request(Some(git_repo), api, args.target.into())?;
    change::request_change(&detail.request)?;
    if context.target.remote.is_empty() {
        return Err(crate::error::CliError::usage(
            "request checkout requires a configured Scope Git remote",
        )
        .into());
    }
    if !detail.request.permissions.can_pull_branch {
        return Err(crate::error::CliError::new(ErrorResponse::new(
            ErrorCode::Forbidden,
            "request branch is unavailable or no longer advertised; use an existing local branch or fetch main",
        ))
        .into());
    }
    super::native_git::checkout(git_repo, api, context, detail.request, args.branch)
}

pub(super) fn diff_request(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    args: RequestDiffArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    if args.comparison == Some(args::ComparisonArg::Commit) && args.commit.is_none() {
        return Err(crate::error::CliError::usage(
            "--comparison commit requires --commit and --revision",
        )
        .into());
    }
    if args.commit.is_some()
        && args
            .comparison
            .is_some_and(|mode| mode != args::ComparisonArg::Commit)
    {
        return Err(crate::error::CliError::usage("--commit requires --comparison commit").into());
    }
    let (context, request_id, detail) = load_exact_request(git_repo, api, args.target.into())?;
    change::request_change(&detail.request)?;
    let target = api_target(&context, &request_id);
    let comparison_mode = args.comparison.unwrap_or(if args.commit.is_some() {
        args::ComparisonArg::Commit
    } else {
        args::ComparisonArg::Request
    });
    let revisions = request_revisions(
        api,
        target,
        args.revision.as_deref(),
        args.commit.as_deref(),
        Some(comparison_mode.wire()),
        if crate::execution::json() {
            RevisionFiles::All
        } else {
            RevisionFiles::Selected
        },
    )?;
    let comparison_mode = revisions
        .comparison
        .as_ref()
        .map(|comparison| args::ComparisonArg::from(comparison.mode))
        .unwrap_or(comparison_mode);
    let selected = stack::review_revision(&revisions);
    if args.path.is_none()
        && let Some(commit) = args.commit.as_deref()
        && !selected.is_some_and(|revision| revision.commits.iter().any(|item| item.oid == commit))
    {
        return Err(crate::error::CliError::new(ErrorResponse::new(
            ErrorCode::NotFound,
            "the selected commit is not available in the server's visible revision inspection",
        ))
        .into());
    }
    let mut lines = Vec::new();
    let mut files = Vec::new();
    if let Some(revision) = selected {
        lines.push(format!(
            "Request {request_id}, revision {} ({})",
            terminal_text(&revision.id),
            comparison_mode.wire()
        ));
        let left_out = left_out_files(&revisions, revision);
        let inspection = revisions
            .comparison
            .as_ref()
            .map_or(revision.inspection, |comparison| comparison.inspection);
        if inspection == RequestRevisionInspectionState::Unavailable {
            lines.push(
                "This revision was pushed before the repository moved to native Scope VCS, so its changes weren't kept."
                    .to_string(),
            );
        } else if let Some(note) = &left_out {
            lines.push(note.clone());
        } else if inspection != RequestRevisionInspectionState::Complete {
            lines.push(format!(
                "Inspection is {:?}; the server has not provided a complete file list.",
                inspection
            ));
        }
        let entries = diff_entries(
            &revisions,
            revision,
            DiffSelection {
                commit: args.commit.as_deref(),
                path: args.path.as_deref(),
            },
            comparison_mode,
        );
        let stat =
            super::line_counts::DiffStat::new(entries.iter().filter_map(|entry| match entry {
                DiffEntry::File { file, .. } => Some(*file),
                DiffEntry::Line(_) | DiffEntry::Unlisted { .. } => None,
            }));
        let mut together = match &revisions.comparison {
            Some(comparison) if !args.stat && args.path.is_none() && entries.len() > 1 => {
                file_diffs_together(
                    api,
                    target,
                    DiffSource {
                        revision: &comparison.revision_id,
                        commit: args.commit.as_deref(),
                    },
                    comparison_mode,
                    entries.len(),
                )
            }
            _ => HashMap::new(),
        };
        for entry in entries {
            let (source, commit_oid, path) = match entry {
                DiffEntry::Line(line) => {
                    lines.push(line);
                    continue;
                }
                DiffEntry::File { file, .. } if args.stat => {
                    lines.push(stat.row(file));
                    continue;
                }
                DiffEntry::Unlisted { path, .. } if args.stat => {
                    lines.push(format!(
                        "  {} is not in the server's file list.",
                        terminal_text(path)
                    ));
                    continue;
                }
                DiffEntry::File {
                    source,
                    commit_oid,
                    file,
                } => (source, commit_oid, file.path.as_str()),
                DiffEntry::Unlisted {
                    source,
                    commit_oid,
                    path,
                } => (source, commit_oid, path),
            };
            let diff = match together.remove(path) {
                Some(diff) => diff,
                None => request_file_diff(
                    api,
                    RequestFileDiffParams {
                        target,
                        revision: source.revision,
                        commit: source.commit,
                        comparison: comparison_mode.wire(),
                        path,
                    },
                )?,
            };
            lines.extend(super::diff::file_diff_lines(&diff));
            files.push(InspectedFile { commit_oid, diff });
        }
        lines.extend(
            left_out
                .filter(|_| args.path.is_none())
                .or_else(|| stat.summary()),
        );
    } else {
        lines.push("No visible request revisions.".to_string());
    }
    Ok(RequestCommandOutcome::new(
        "request.diff",
        DiffResult {
            repo: context.repo,
            request_id,
            revisions,
            files,
        },
        lines,
    ))
}

pub(super) fn left_out_files(
    revisions: &scope_api_contract::RequestRevisionListResponse,
    revision: &scope_api_contract::RequestRevisionResponse,
) -> Option<String> {
    let comparison = revisions.comparison.as_ref()?;
    let listed = comparison.files.len();
    let head = comparison.head_oid.as_ref().map(GitOid::as_str);
    let changed = revision
        .commits
        .iter()
        .find(|commit| Some(commit.oid.as_str()) == head)
        .filter(|_| comparison.mode != RequestComparisonMode::Push)
        .map_or(listed, |commit| commit.change_count);
    if changed > listed {
        return Some(format!(
            "Only {listed} of {changed} changed files are listed; {} are left out.",
            changed - listed
        ));
    }
    (comparison.inspection == RequestRevisionInspectionState::Incomplete)
        .then(|| format!("Only {listed} changed files are listed; the rest are left out."))
}

pub(super) fn file_diffs_together(
    api: ApiSession<'_>,
    target: crate::api::RequestTarget<'_>,
    source: DiffSource<'_>,
    comparison_mode: args::ComparisonArg,
    listed: usize,
) -> HashMap<String, ReviewFileDiffResponse> {
    let mut diffs = HashMap::with_capacity(listed);
    let mut after = None;
    while diffs.len() < listed {
        let query = crate::api::RequestFileDiffPageQuery {
            comparison: comparison_mode.wire(),
            commit: source.commit,
            after: after.as_deref(),
        };
        let Ok(page) = crate::api::request_file_diff_page(api, target, source.revision, &query)
        else {
            break;
        };
        let known = diffs.len();
        diffs.extend(page.files.into_iter().map(|diff| (diff.path.clone(), diff)));
        after = page.next_after;
        if after.is_none() || diffs.len() == known {
            break;
        }
    }
    diffs
}

#[derive(Clone, Copy)]
struct DiffSelection<'a> {
    commit: Option<&'a str>,
    path: Option<&'a str>,
}

#[derive(Clone, Copy)]
pub(super) struct DiffSource<'a> {
    pub(super) revision: &'a str,
    pub(super) commit: Option<&'a str>,
}

enum DiffEntry<'a> {
    Line(String),
    File {
        source: DiffSource<'a>,
        commit_oid: String,
        file: &'a CommitFileResponse,
    },
    Unlisted {
        source: DiffSource<'a>,
        commit_oid: String,
        path: &'a str,
    },
}

fn diff_entries<'a>(
    revisions: &'a scope_api_contract::RequestRevisionListResponse,
    revision: &'a scope_api_contract::RequestRevisionResponse,
    selection: DiffSelection<'a>,
    comparison_mode: args::ComparisonArg,
) -> Vec<DiffEntry<'a>> {
    let DiffSelection { commit, path } = selection;
    let path_matches = |file: &&CommitFileResponse| {
        path.is_none_or(|path| {
            let path = path.trim_start_matches('/');
            std::iter::once(&file.path)
                .chain(&file.old_path)
                .any(|candidate| candidate.trim_start_matches('/') == path)
        })
    };
    let mut entries = Vec::new();
    if let Some(comparison) = &revisions.comparison {
        let source = DiffSource {
            revision: &comparison.revision_id,
            commit,
        };
        let commit_oid = comparison
            .head_oid
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default();
        entries.extend(
            comparison
                .files
                .iter()
                .filter(path_matches)
                .map(|file| DiffEntry::File {
                    source,
                    commit_oid: commit_oid.clone(),
                    file,
                }),
        );
        if let Some(path) = path
            && entries.is_empty()
            && left_out_files(revisions, revision).is_some()
        {
            entries.push(DiffEntry::Unlisted {
                source,
                commit_oid,
                path,
            });
        }
        return entries;
    }
    for listed_commit in revision
        .commits
        .iter()
        .filter(|candidate| commit.is_none_or(|oid| candidate.oid == oid))
    {
        entries.push(DiffEntry::Line(format!(
            "{} {}",
            short_oid(&listed_commit.oid),
            terminal_text(&listed_commit.message)
        )));
        if path.is_none() || comparison_mode == args::ComparisonArg::Push {
            let source = DiffSource {
                revision: &revision.id,
                commit: Some(&listed_commit.oid),
            };
            entries.extend(listed_commit.files.iter().filter(path_matches).map(|file| {
                DiffEntry::File {
                    source,
                    commit_oid: listed_commit.oid.clone(),
                    file,
                }
            }));
        }
        if listed_commit.files_truncated {
            entries.push(DiffEntry::Line("  File list is truncated.".to_string()));
        }
    }
    if let (Some(commit), Some(path)) = (commit, path) {
        let source = DiffSource {
            revision: &revision.id,
            commit: Some(commit),
        };
        let listed = revision
            .commits
            .iter()
            .find(|candidate| candidate.oid == commit)
            .and_then(|candidate| candidate.files.iter().find(path_matches));
        entries.push(match listed {
            Some(file) => DiffEntry::File {
                source,
                commit_oid: commit.to_string(),
                file,
            },
            None => DiffEntry::Unlisted {
                source,
                commit_oid: commit.to_string(),
                path,
            },
        });
    }
    entries
}

pub(super) fn request_ci(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    args: RequestCiArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    let (context, request_id, detail) = load_exact_request(git_repo, api, args.target.into())?;
    change::request_change(&detail.request)?;
    let target = api_target(&context, &request_id);
    let checks = if args.approve {
        let head = match args.head {
            Some(head) => head,
            None => crate::api::request_checks(api, target)?
                .head_oid
                .map(|oid| oid.as_str().to_string())
                .context("Scope did not report a head to approve; pass --head")?,
        };
        let expected_head_oid = head
            .parse::<crate::api::GitOid>()
            .map_err(|error| anyhow::anyhow!("--head: {error}"))?;
        crate::api::approve_request_checks(api, target, expected_head_oid)?
    } else {
        crate::api::request_checks(api, target)?
    };
    let (checks, unfinished) = match args.wait {
        Some(seconds) => {
            checks_wait::wait_for_ci(checks, Duration::from_secs(seconds), Instant::now(), || {
                crate::api::request_checks(api, target)
            })?
        }
        None => (checks, None),
    };
    let lines =
        super::render::request_checks_lines(&checks, detail.request.permissions.can_push_branch);
    let outcome = RequestCommandOutcome::new(
        "request.ci",
        ChecksResult {
            repo: context.repo,
            checks,
        },
        lines,
    );
    Ok(match unfinished {
        Some(error) => outcome.then_fail(error),
        None => outcome,
    })
}
