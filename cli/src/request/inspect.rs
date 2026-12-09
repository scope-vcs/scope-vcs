use super::*;
use crate::api::ApiSession;
use crate::display::terminal_text;
use crate::{
    api::{RequestFileDiffParams, request_file_diff, request_revisions},
    git_repo::{
        branch_config_value, fetch_scope_remote_with_bearer, git_output_in_repo, run_git_in_repo,
        scope_remote_head_oid,
    },
};
use args::{RequestCheckoutArgs, RequestCiArgs, RequestDiffArgs};
use scope_api_contract::{CommitFileResponse, RequestRevisionInspectionState};

pub(super) fn checkout_request(
    git_repo: &GitRepo,
    api: ApiSession<'_>,
    args: RequestCheckoutArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    let (context, request_id, detail) = load_exact_request(Some(git_repo), api, args.target)?;
    let change = change::request_change(&detail.request)?.clone();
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
    if super::native_git::is_native(&context) {
        return super::native_git::checkout(git_repo, api, context, detail.request, args.branch);
    }
    let branch = args.branch.unwrap_or_else(|| change.branch_name.clone());
    if !try_run_git_in_repo(git_repo, &["check-ref-format", "--branch", &branch])? {
        return Err(crate::error::CliError::usage("invalid local branch name").into());
    }
    let local_ref = format!("refs/heads/{branch}");
    let exists = try_run_git_in_repo(git_repo, &["show-ref", "--verify", "--quiet", &local_ref])?;
    ensure_checkout_branch_matches_request(
        git_repo,
        &branch,
        &request_id,
        &change.head_oid,
        exists,
    )?;
    fetch_scope_remote_with_bearer(
        git_repo,
        &context
            .target
            .url_for_view(&detail.request.view.clone().into()),
        &context.target.remote,
        &change.branch_name,
        api.bearer,
        None,
        "refresh Scope Git remote failed; the request was not changed",
    )?;
    let fetched = scope_remote_head_oid(git_repo, &context.target.remote, &change.branch_name)?
        .context("request fetch did not produce a remote ref")?;
    if fetched != change.head_oid.as_str() {
        bail!(
            "request {request_id} changed during checkout; no branch was switched; retry scope request checkout --request {request_id}"
        );
    }
    if let scope_api_contract::RequestBase::Request {
        request_id: parent_id,
        head_oid,
        ..
    } = &change.base
    {
        if !try_run_git_in_repo(
            git_repo,
            &["cat-file", "-e", &format!("{head_oid}^{{commit}}")],
        )? {
            let parent = get_request(api, api_target(&context, parent_id))?.request;
            if let Some(parent_change) = &parent.change
                && matches!(
                    parent.state,
                    scope_api_contract::RequestState::Draft
                        | scope_api_contract::RequestState::Open
                )
            {
                crate::git_repo::fetch_scope_parent_with_bearer(
                    git_repo,
                    &context
                        .target
                        .url_for_view(&detail.request.view.clone().into()),
                    &parent_change.branch_name,
                    parent_id,
                    api.bearer,
                )?;
            }
        }
        if !try_run_git_in_repo(
            git_repo,
            &["cat-file", "-e", &format!("{head_oid}^{{commit}}")],
        )? {
            return Err(crate::error::CliError::conflict(
                "the pinned parent object is unavailable; no branch was switched",
            )
            .into());
        }
        run_git_in_repo(
            git_repo,
            &[
                "update-ref",
                &format!("refs/scope/parents/{parent_id}"),
                head_oid.as_str(),
            ],
        )?;
    }
    let recovery = |step: &str, error: anyhow::Error| -> anyhow::Error {
        crate::error::CliError::partial(
            format!("request {request_id} was fetched, but {step} failed: {error}. After resolving the Git error, retry `scope request checkout --remote {} --request {request_id} --branch {branch}`", context.target.remote),
            serde_json::json!({
                "request_id": request_id,
                "branch": branch,
                "failed_step": step,
                "fetched_head_oid": fetched,
                "retry_command": ["scope", "request", "checkout", "--remote", context.target.remote, "--request", request_id, "--branch", branch],
            }),
        ).into()
    };
    store_request_metadata(git_repo, &branch, &context, &detail.request)
        .map_err(|error| recovery("save_local_metadata", error))?;
    switch_request_branch(git_repo, &branch, &fetched, exists)
        .map_err(|error| recovery("switch_local_branch", error))?;
    track_request_branch_ref(
        git_repo,
        &branch,
        &context.target,
        &change.branch_name,
        &fetched,
    )
    .map_err(|error| recovery("configure_tracking", error))?;
    Ok(RequestCommandOutcome::new(
        "request.checkout",
        RequestCommandResult::Checkout(CheckoutResult {
            repo: context.repo,
            request: detail.request,
            branch: branch.clone(),
            head_oid: fetched.clone(),
        }),
        vec![format!(
            "Checked out request {request_id} on {branch} ({})",
            short_oid(&fetched)
        )],
    ))
}

fn ensure_checkout_branch_matches_request(
    git_repo: &GitRepo,
    branch: &str,
    request_id: &str,
    request_head: &str,
    exists: bool,
) -> anyhow::Result<()> {
    if !exists {
        return Ok(());
    }
    match branch_config_value(git_repo, branch, local::REQUEST_ID_KEY)?.as_deref() {
        Some(bound_id) if bound_id == request_id => Ok(()),
        Some(_) => Err(crate::error::CliError::usage(format!(
            "local branch '{branch}' is linked to another request; choose a new name with --branch"
        ))
        .into()),
        None => {
            let local_ref = format!("refs/heads/{branch}");
            let output = git_output_in_repo(git_repo, &["rev-parse", "--verify", &local_ref])?;
            let local_head = String::from_utf8_lossy(&output.stdout);
            if output.status.success() && local_head.trim() == request_head {
                Ok(())
            } else {
                Err(crate::error::CliError::usage(format!(
                    "local branch '{branch}' is not linked to request {request_id} and has a different head; choose a new name with --branch"
                ))
                .into())
            }
        }
    }
}

fn switch_request_branch(
    git_repo: &GitRepo,
    branch: &str,
    head: &str,
    exists: bool,
) -> anyhow::Result<()> {
    if exists {
        let local_ref = format!("refs/heads/{branch}");
        if !try_run_git_in_repo(git_repo, &["merge-base", "--is-ancestor", &local_ref, head])? {
            return Err(crate::error::CliError::usage(format!("local branch '{branch}' has unpublished or diverged commits; choose a new --branch to preserve it")).into());
        }
        run_git_in_repo(git_repo, &["switch", "--quiet", branch])?;
        run_git_in_repo(git_repo, &["merge", "--quiet", "--ff-only", head])?;
    } else {
        run_git_in_repo(
            git_repo,
            &["switch", "--quiet", "--no-track", "-c", branch, head],
        )?;
    }
    Ok(())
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
    let (context, request_id, detail) = load_exact_request(git_repo, api, args.target)?;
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
        let inspection = revisions
            .comparison
            .as_ref()
            .map_or(revision.inspection, |comparison| comparison.inspection);
        if inspection != RequestRevisionInspectionState::Complete {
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
            let diff = request_file_diff(
                api,
                RequestFileDiffParams {
                    target,
                    revision: source.revision,
                    commit: source.commit,
                    comparison: comparison_mode.wire(),
                    path,
                },
            )?;
            lines.extend(super::diff::file_diff_lines(&diff));
            files.push(InspectedFile { commit_oid, diff });
        }
        lines.extend(stat.summary());
    } else {
        lines.push("No visible request revisions.".to_string());
    }
    Ok(RequestCommandOutcome::new(
        "request.diff",
        RequestCommandResult::Diff(DiffResult {
            repo: context.repo,
            request_id,
            revisions,
            files,
        }),
        lines,
    ))
}

#[derive(Clone, Copy)]
struct DiffSelection<'a> {
    commit: Option<&'a str>,
    path: Option<&'a str>,
}

#[derive(Clone, Copy)]
struct DiffSource<'a> {
    revision: &'a str,
    commit: Option<&'a str>,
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
    let (context, request_id, detail) = load_exact_request(git_repo, api, args.target)?;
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
        let expected_head_oid = crate::api::GitOid::try_from(head.as_str())
            .map_err(|error| anyhow::anyhow!("--head: {error}"))?;
        crate::api::approve_request_checks(api, target, expected_head_oid)?
    } else {
        crate::api::request_checks(api, target)?
    };
    let lines = super::render::request_checks_lines(&checks);
    Ok(RequestCommandOutcome::new(
        "request.ci",
        RequestCommandResult::Checks(ChecksResult {
            repo: context.repo,
            checks,
        }),
        lines,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::fs;

    #[test]
    fn checkout_only_adopts_an_unbound_existing_branch_at_the_request_head() {
        let dir = TempDir::git_repo("request-checkout-adopt-exact-head", "main");
        dir.run_git(["config", "user.email", "scope@example.test"]);
        dir.run_git(["config", "user.name", "Scope Test"]);
        dir.run_git(["commit", "--allow-empty", "-m", "base"]);
        let repo = GitRepo {
            root: dir.path().to_path_buf(),
        };
        let base = head_oid(&repo).unwrap();
        dir.run_git(["branch", "request-change"]);

        ensure_checkout_branch_matches_request(&repo, "request-change", "req_one", &base, true)
            .unwrap();
        dir.run_git(["commit", "--allow-empty", "-m", "next"]);
        let next = head_oid(&repo).unwrap();
        let error =
            ensure_checkout_branch_matches_request(&repo, "request-change", "req_one", &next, true)
                .unwrap_err();
        assert!(error.to_string().contains("different head"));
        assert_eq!(
            branch_config_value(&repo, "request-change", "scopeRequestId").unwrap(),
            None
        );

        dir.run_git([
            "config",
            "branch.request-change.scopeRequestId",
            "req_other",
        ]);
        let error =
            ensure_checkout_branch_matches_request(&repo, "request-change", "req_one", &base, true)
                .unwrap_err();
        assert!(error.to_string().contains("another request"));
        assert_eq!(
            branch_config_value(&repo, "request-change", "scopeRequestId").unwrap(),
            Some("req_other".to_string())
        );
    }

    #[test]
    fn checkout_preserves_unpublished_branch_commits() {
        let dir = TempDir::git_repo("request-checkout-preserve", "main");
        fs::write(dir.path().join("file.txt"), "initial\n").unwrap();
        dir.run_git(["add", "."]);
        dir.run_git([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "-m",
            "initial",
        ]);
        let repo = GitRepo {
            root: dir.path().to_path_buf(),
        };
        let remote_head = head_oid(&repo).unwrap();
        dir.run_git(["switch", "-c", "request-change"]);
        fs::write(dir.path().join("file.txt"), "unpublished\n").unwrap();
        dir.run_git(["add", "."]);
        dir.run_git([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "-m",
            "unpublished",
        ]);
        let unpublished = head_oid(&repo).unwrap();
        dir.run_git(["switch", "main"]);
        let error = switch_request_branch(&repo, "request-change", &remote_head, true).unwrap_err();
        assert!(error.to_string().contains("unpublished or diverged"));
        assert_eq!(current_branch(&repo).unwrap(), "main");
        dir.run_git(["switch", "request-change"]);
        assert_eq!(head_oid(&repo).unwrap(), unpublished);
    }

    #[test]
    fn checkout_creates_and_fast_forwards_without_losing_content() {
        let dir = TempDir::git_repo("request-checkout-ff", "main");
        fs::write(dir.path().join("file.txt"), "initial\n").unwrap();
        dir.run_git(["add", "."]);
        dir.run_git([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "-m",
            "initial",
        ]);
        let repo = GitRepo {
            root: dir.path().to_path_buf(),
        };
        let base = head_oid(&repo).unwrap();
        switch_request_branch(&repo, "request-change", &base, false).unwrap();
        dir.run_git(["switch", "main"]);
        fs::write(dir.path().join("file.txt"), "remote advance\n").unwrap();
        dir.run_git(["add", "."]);
        dir.run_git([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "-m",
            "advance",
        ]);
        let next = head_oid(&repo).unwrap();
        switch_request_branch(&repo, "request-change", &next, true).unwrap();
        assert_eq!(current_branch(&repo).unwrap(), "request-change");
        assert_eq!(head_oid(&repo).unwrap(), next);
        assert_eq!(
            fs::read_to_string(dir.path().join("file.txt")).unwrap(),
            "remote advance\n"
        );
    }
}
