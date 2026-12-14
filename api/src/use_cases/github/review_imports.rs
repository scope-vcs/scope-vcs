use crate::after_commit::{AfterCommit, Wakeup};
use crate::{
    error::ApiError,
    github::{GitHubPullReview, GitHubPullReviewComment, webhook::GitHubReviewDelivery},
    persistence::unix_now,
    repo_events::RepoChangeReason,
    state::AppState,
    use_cases::{
        github::review_bot_statuses::note_review_bot_activity,
        request_discussion_mutation::first_valid_anchor,
    },
};
use authors::ImportAuthors;
use scope_domain::{
    github::account::GitHubAccount,
    github::connection::GitHubConnection,
    repository::access::{RepositoryAccess, RepositoryAccessContext},
    requests::{
        GitHubReviewImportSubject, Request, RequestDiscussion, RequestDiscussionStatus,
        RequestRevision, github_comment_anchors, github_comment_body, github_retry_at,
        github_review_anchor, github_review_body, github_review_client_id,
        github_review_comment_client_id, github_thread_resolutions_to_import, github_thread_status,
    },
};
use scope_postgres::db::{
    GitHubImportedComment, GitHubReviewBotReconcile, GitHubReviewImportFinish,
    GitHubReviewImportJob, GitHubThreadTransition, ImportGitHubReviewCommand,
    QueueGitHubReviewImport, SkipGitHubReview, TransitionGitHubDiscussionCommand,
};
use std::collections::{BTreeMap, BTreeSet};

mod authors;

const BATCH_SIZE: u64 = 10;
const LEASE_SECS: u64 = 5 * 60;

pub(crate) async fn queue_github_review_delivery(
    state: &AppState,
    delivery: GitHubReviewDelivery,
    now_unix: u64,
) -> Result<(), ApiError> {
    let Some(connection) = state
        .metadata
        .repositories()
        .github_connection_for_github_repository(delivery.github_repository_id)
        .await?
    else {
        return Ok(());
    };
    let accepted = state
        .metadata
        .requests()
        .queue_github_review_import(
            &QueueGitHubReviewImport {
                request_id: delivery.request_id,
                repo_id: connection.repository_id,
                github_repository_id: delivery.github_repository_id,
                pull_number: delivery.pull_number,
                subject: delivery.subject,
            },
            &delivery.accounts,
            now_unix,
        )
        .await?;
    if accepted {
        state.after_commit([AfterCommit::Wake(Wakeup::GitHubReviewImports)]);
    }
    Ok(())
}

pub(crate) async fn sync_thread_resolutions(
    state: &AppState,
    reconcile: &GitHubReviewBotReconcile,
) -> Result<(), ApiError> {
    let Some(app) = state.github.as_ref() else {
        return Ok(());
    };
    let requests = state.metadata.requests();
    let sync = requests.github_thread_sync(&reconcile.request_id).await?;
    if sync.open.is_empty() && sync.pending.is_empty() {
        return Ok(());
    }
    let (open_head, threads) = app
        .pull_request_review_threads(
            reconcile.installation_id,
            &reconcile.github_full_name,
            reconcile.github_repository_id,
            reconcile.number,
        )
        .await?;
    let mut queued = false;
    for subject in github_thread_resolutions_to_import(&threads, &sync.open) {
        queued |= requests
            .queue_github_review_import(
                &QueueGitHubReviewImport {
                    request_id: reconcile.request_id.clone(),
                    repo_id: reconcile.repo_id.clone(),
                    github_repository_id: reconcile.github_repository_id,
                    pull_number: reconcile.number,
                    subject,
                },
                &[],
                unix_now()?,
            )
            .await?;
    }
    if queued {
        state.after_commit([AfterCommit::Wake(Wakeup::GitHubReviewImports)]);
    }
    if let Some(head) = open_head
        && !sync.pending.is_empty()
    {
        let by_client = threads
            .into_iter()
            .filter_map(|thread| {
                let root = thread.root_comment_id?;
                Some((github_review_comment_client_id(root), (root, thread)))
            })
            .collect::<BTreeMap<_, _>>();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
        for (client_id, link_id) in sync.pending {
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            let Some((root, thread)) = by_client.get(&client_id) else {
                continue;
            };
            if !thread.resolved && !thread.viewer_can_resolve {
                continue;
            }
            let result = requests
                .sync_github_resolution(reconcile, &client_id, &link_id, &head, async || {
                    if thread.resolved {
                        return Ok(());
                    }
                    app.resolve_review_thread(reconcile.installation_id, &thread.node_id)
                        .await
                })
                .await;
            if let Err(error) = result {
                if error.retry_at_unix().is_some() {
                    return Err(error);
                }
                tracing::warn!(
                    request_id = reconcile.request_id,
                    root_comment_id = root,
                    error = %error.operator_diagnostic(),
                    "resolving a GitHub review thread failed"
                );
            }
        }
    }
    Ok(())
}

pub(crate) async fn import_due_github_reviews(
    state: &AppState,
    now_unix: u64,
) -> Result<usize, ApiError> {
    let requests = state.metadata.requests();
    let jobs = requests
        .claim_due_github_review_imports(now_unix, now_unix.saturating_add(LEASE_SECS), BATCH_SIZE)
        .await?;
    let mut imported = 0;
    for job in jobs {
        let finish = match run_job(state, &job).await {
            Ok(None) => {
                imported += 1;
                GitHubReviewImportFinish::Done
            }
            Ok(Some(refusals)) => {
                imported += 1;
                GitHubReviewImportFinish::Record {
                    error: refusals,
                    retry_at_unix: None,
                }
            }
            Err(error) => {
                let retry_at_unix = github_retry_at(job.attempts, now_unix);
                let error = error.into_operator_diagnostic();
                tracing::warn!(
                    request_id = job.request_id,
                    attempts = job.attempts,
                    gives_up = retry_at_unix.is_none(),
                    %error,
                    "importing a GitHub review failed"
                );
                GitHubReviewImportFinish::Record {
                    error,
                    retry_at_unix,
                }
            }
        };
        requests.finish_github_review_import(&job, finish).await?;
    }
    Ok(imported)
}

async fn run_job(
    state: &AppState,
    job: &GitHubReviewImportJob,
) -> Result<Option<String>, ApiError> {
    let connected = super::connected_github(state, &job.repo_id, job.github_repository_id);
    let Some(connection) = connected.await? else {
        return Ok(None);
    };
    let mut authors = ImportAuthors::load(state, &connection).await?;
    import_subject(state, &connection, job, &mut authors).await?;
    Ok(authors.refusals())
}

async fn import_subject(
    state: &AppState,
    connection: &GitHubConnection,
    job: &GitHubReviewImportJob,
    authors: &mut ImportAuthors<'_>,
) -> Result<(), ApiError> {
    match job.subject {
        GitHubReviewImportSubject::Review { review_id } => {
            let app = state.github_app()?;
            let Some(review) = app
                .pull_request_review(
                    connection.installation_id,
                    &connection.github_full_name,
                    job.pull_number,
                    review_id,
                )
                .await?
            else {
                return Ok(());
            };
            if !authors.admits(&review.author).await? && authors.awaits_listing(&review.author) {
                return skip_review(state, job, review_id, &review.author).await;
            }
            let comments = app
                .pull_request_review_comments(
                    connection.installation_id,
                    &connection.github_full_name,
                    job.pull_number,
                    review_id,
                )
                .await?
                .unwrap_or_default();
            if import_comments(state, connection, job, authors, Some(review), comments).await? {
                state
                    .metadata
                    .requests()
                    .record_github_review_imported(&job.request_id, review_id)
                    .await?;
                note_review_bot_activity(state, job.github_repository_id, job.pull_number).await?;
            }
            Ok(())
        }
        GitHubReviewImportSubject::Reply { comment_id } => {
            let Some(comment) = state
                .github_app()?
                .pull_request_review_comment(
                    connection.installation_id,
                    &connection.github_full_name,
                    comment_id,
                )
                .await?
            else {
                return Ok(());
            };
            import_comments(state, connection, job, authors, None, vec![comment])
                .await
                .map(drop)
        }
        GitHubReviewImportSubject::Thread {
            root_comment_id,
            ref node_id,
            resolved,
            github_account_id,
        } => {
            let Some(thread) = state
                .github_app()?
                .review_thread(connection.installation_id, node_id)
                .await?
            else {
                return Ok(());
            };
            if thread.root_comment_id != Some(root_comment_id) {
                return Ok(());
            }
            let Some(status) = github_thread_status(resolved, thread.resolved) else {
                return Ok(());
            };
            let actor = match status {
                RequestDiscussionStatus::Resolved => thread.resolver,
                RequestDiscussionStatus::Open => {
                    state
                        .metadata
                        .requests()
                        .github_account(github_account_id)
                        .await?
                }
            };
            let Some(actor) = actor else {
                return Ok(());
            };
            if !authors.admits(&actor).await? {
                return Ok(());
            }
            let transition = state
                .metadata
                .requests()
                .transition_github_discussion(TransitionGitHubDiscussionCommand {
                    request_id: job.request_id.clone(),
                    github_link_id: job.github_link_id.clone(),
                    root_comment_id,
                    claim_token: job.claim_token.clone(),
                    resolver: actor,
                    status,
                    now_unix: unix_now()?,
                })
                .await?;
            match transition {
                GitHubThreadTransition::Applied(import) => {
                    publish(state, &import.request, &import.discussions).await;
                    Ok(())
                }
                GitHubThreadTransition::Unchanged
                | GitHubThreadTransition::Superseded
                | GitHubThreadTransition::Ignored => Ok(()),
                GitHubThreadTransition::MissingDiscussion => Err(ApiError::conflict(
                    "the GitHub thread's root comment has not been imported yet",
                )),
            }
        }
    }
}

async fn import_comments(
    state: &AppState,
    connection: &GitHubConnection,
    job: &GitHubReviewImportJob,
    authors: &mut ImportAuthors<'_>,
    review: Option<GitHubPullReview>,
    fetched: Vec<GitHubPullReviewComment>,
) -> Result<bool, ApiError> {
    let requests = state.metadata.requests();
    let Some(request) = requests
        .request_by_id(&job.request_id)
        .await?
        .filter(|request| request.repo_id == job.repo_id)
    else {
        return Ok(false);
    };
    let review = match review {
        Some(review) if authors.admits(&review.author).await? => Some(review),
        _ => None,
    };
    let mut comments = Vec::with_capacity(fetched.len());
    for comment in fetched {
        if authors.admits(&comment.author).await? {
            comments.push(comment);
        }
    }
    let known = comments
        .iter()
        .map(|comment| comment.id)
        .collect::<BTreeSet<_>>();
    let review_body = review.as_ref().and_then(|review| {
        github_review_body(
            &authors.standing(&review.author),
            &review.body,
            !known.is_empty(),
        )
    });
    let missing_roots = comments
        .iter()
        .filter_map(|comment| comment.in_reply_to_id)
        .filter(|root_id| !known.contains(root_id))
        .collect::<BTreeSet<_>>();
    let vouched_roots = comments
        .iter()
        .filter(|comment| authors.vouches_for_thread_root(&comment.author))
        .filter_map(|comment| comment.in_reply_to_id)
        .collect::<BTreeSet<_>>();
    for root_id in missing_roots {
        if requests
            .request_has_github_discussion(&request.id, &github_review_comment_client_id(root_id))
            .await?
        {
            continue;
        }
        if let Some(root) = state
            .github_app()?
            .pull_request_review_comment(
                connection.installation_id,
                &connection.github_full_name,
                root_id,
            )
            .await?
            && ((vouched_roots.contains(&root_id) && authors.awaits_listing(&root.author))
                || authors.admits(&root.author).await?)
        {
            comments.push(root);
        }
    }
    comments.sort_by_key(|comment| (comment.in_reply_to_id.is_some(), comment.id));
    let revisions = revisions_for_commits(
        state,
        &request,
        review
            .iter()
            .filter_map(|review| review.commit_oid.as_deref())
            .chain(comments.iter().flat_map(|comment| {
                [
                    comment.position.commit_oid.as_str(),
                    comment.position.original_commit_oid.as_str(),
                ]
            })),
    )
    .await?;
    let repo = full_view_context(state, &request.repo_id).await?;
    let now_unix = unix_now()?;
    let mut accounts = BTreeMap::<u64, GitHubAccount>::new();
    let mut imported = Vec::new();
    if let Some(review) = review
        && let Some(body) = review_body
    {
        accounts.insert(review.author.id, review.author.clone());
        imported.push(GitHubImportedComment {
            client_id: github_review_client_id(review.id),
            reply_to_client_id: None,
            github_account_id: review.author.id,
            source_url: review.source_url,
            body_markdown: body,
            anchor: github_review_anchor(review.commit_oid.as_deref(), &revisions),
            created_at_unix: review.submitted_at_unix.unwrap_or(now_unix),
        });
    }
    for comment in comments {
        let Some(body) = github_comment_body(&comment.body) else {
            continue;
        };
        let anchor = match comment.in_reply_to_id {
            Some(root_id) if known.contains(&root_id) => None,
            _ => {
                first_valid_anchor(
                    state,
                    &repo,
                    &request,
                    github_comment_anchors(&comment.position, &revisions),
                )
                .await?
            }
        };
        accounts.insert(comment.author.id, comment.author.clone());
        imported.push(GitHubImportedComment {
            client_id: github_review_comment_client_id(comment.id),
            reply_to_client_id: comment.in_reply_to_id.map(github_review_comment_client_id),
            github_account_id: comment.author.id,
            source_url: comment.source_url,
            body_markdown: body,
            anchor,
            created_at_unix: comment.created_at_unix.unwrap_or(now_unix),
        });
    }
    if imported.is_empty() {
        return Ok(true);
    }
    let Some(import) = requests
        .import_github_review(ImportGitHubReviewCommand {
            request_id: request.id.clone(),
            github_link_id: job.github_link_id.clone(),
            accounts: accounts.into_values().collect(),
            comments: imported,
            now_unix,
        })
        .await?
    else {
        return Ok(false);
    };
    publish(state, &import.request, &import.discussions).await;
    Ok(true)
}

async fn skip_review(
    state: &AppState,
    job: &GitHubReviewImportJob,
    review_id: u64,
    author: &GitHubAccount,
) -> Result<(), ApiError> {
    let recorded = state
        .metadata
        .requests()
        .skip_github_review(
            &SkipGitHubReview {
                request_id: job.request_id.clone(),
                review_id,
                repo_id: job.repo_id.clone(),
                github_repository_id: job.github_repository_id,
                pull_number: job.pull_number,
                github_link_id: job.github_link_id.clone(),
            },
            author,
            unix_now()?,
        )
        .await?;
    if !recorded {
        return Ok(());
    }
    let reason = RepoChangeReason::GitHubConnectionChanged;
    state
        .after_commit_for_repo(&job.repo_id, |incarnation| {
            [AfterCommit::request_summary(incarnation, reason)]
        })
        .await
}

async fn revisions_for_commits<'a>(
    state: &AppState,
    request: &Request,
    commits: impl Iterator<Item = &'a str>,
) -> Result<Vec<RequestRevision>, ApiError> {
    let requests = state.metadata.requests();
    let mut revisions = Vec::new();
    for commit_oid in commits.collect::<BTreeSet<_>>() {
        let head_oid = requests
            .request_check_evaluation_testing(&request.id, commit_oid)
            .await?
            .filter(|evaluation| !evaluation.tests_check_commit())
            .map_or_else(|| commit_oid.to_string(), |evaluation| evaluation.head_oid);
        if let Some(revision) = requests
            .request_revision_with_head(&request.id, &head_oid)
            .await?
        {
            revisions.push(RequestRevision {
                new_head_oid: commit_oid.to_string(),
                ..revision
            });
        }
    }
    Ok(revisions)
}

pub(super) async fn full_view_context(
    state: &AppState,
    repo_id: &str,
) -> Result<RepositoryAccessContext, ApiError> {
    let repositories = state.metadata.repositories();
    let record = repositories
        .repository_record(repo_id)
        .await?
        .ok_or_else(|| ApiError::not_found("repo not found"))?;
    let views = repositories
        .repository_views(&record.incarnation(), record.content_version)
        .await?;
    Ok(RepositoryAccessContext {
        record,
        access: RepositoryAccess::full_view_reader(&views),
        views,
    })
}

async fn publish(state: &AppState, request: &Request, discussions: &[RequestDiscussion]) {
    let incarnation = match state.repository_incarnation(&request.repo_id).await {
        Ok(Some(incarnation)) => incarnation,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(
                request_id = request.id,
                error = %error.operator_diagnostic(),
                "could not announce imported GitHub review comments"
            );
            return;
        }
    };
    for discussion in discussions {
        state.after_commit([AfterCommit::request_timeline(
            &incarnation,
            request.id.clone(),
            discussion.id.clone(),
            discussion.last_activity_position,
            request.view.clone(),
        )]);
    }
}
