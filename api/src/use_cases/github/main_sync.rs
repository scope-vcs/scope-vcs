use super::{
    pushes::{JobFailure, installation_token, job_outcome, refresh_github_visibility},
    run_imports::announce_import_change,
};
use crate::{
    after_commit::{AfterCommit, Wakeup},
    auth::random_token,
    error::{ApiError, ErrorKind},
    persistence::{generate_prefixed_id, unix_now},
    state::AppState,
    use_cases::{request_lifecycle as lifecycle, request_merge::authorization_moved},
    vcs::github_sync::{GitHubConflict, GitHubMainSyncer, MainSyncOutcome, MainSyncStop},
};
use scope_domain::{
    github::{
        connection::GitHubConnection,
        import::GitHubImportState,
        main_sync::{
            GITHUB_MAIN_CONFLICT_TITLE, GITHUB_MAIN_SYNC_UNAUTHORIZED_MESSAGE, GitHubMainSync,
            github_conflict_description, github_conflict_message, github_conflict_request_name,
        },
    },
    repository::{RepoRecord, access::RepositoryAccessContext},
    requests::{
        EditRequestIdentityInput, Request, RequestBase, RequestState, StartRequestInput,
        github_retry_at, request_actor_role,
    },
};
use scope_postgres::db::GitHubJobOutcome;
use scope_product_analytics::EventSource;
use std::time::{Duration, Instant};

pub(crate) const WORKERS: usize = 2;
const BATCH_SIZE: usize = 2;
const LEASE_SECS: u64 = 25 * 60;
const SYNC_ATTEMPTS: usize = 5;
const RESTART_WINDOW: Duration = Duration::from_secs(30);
const IDLE_RECHECK_SECS: u64 = 15 * 60;
const PAUSED_RECHECK_SECS: u64 = 60 * 60;

pub(crate) async fn request_github_main_sync(
    state: &AppState,
    github_repository_id: u64,
) -> Result<bool, ApiError> {
    let requested = state
        .metadata
        .repositories()
        .request_github_main_sync(github_repository_id, unix_now()?)
        .await?;
    if requested {
        state.after_commit([AfterCommit::Wake(Wakeup::GitHubMainSyncs)]);
    }
    Ok(requested)
}

pub(crate) async fn retry_paused_github_main_sync(
    state: &AppState,
    repo_id: &str,
) -> Result<(), ApiError> {
    let repositories = state.metadata.repositories();
    if let Some(sync) = repositories.github_main_sync(repo_id).await?
        && sync.state == GitHubImportState::Failed
    {
        request_github_main_sync(state, sync.github_repository_id).await?;
    }
    Ok(())
}

pub(crate) async fn sync_due_github_main(
    state: &AppState,
    now_unix: u64,
) -> Result<usize, ApiError> {
    let repositories = state.metadata.repositories();
    let idle_since = (
        now_unix.saturating_sub(IDLE_RECHECK_SECS),
        now_unix.saturating_sub(PAUSED_RECHECK_SECS),
    );
    repositories
        .requeue_idle_github_main_syncs(idle_since, now_unix)
        .await?;
    let mut claimed = 0;
    while claimed < BATCH_SIZE {
        let claim_token = random_token(
            "github_main_sync_claim_",
            "failed to generate GitHub main sync claim token",
        )?;
        let lease_until = now_unix.saturating_add(LEASE_SECS);
        let Some(sync) = repositories
            .claim_due_github_main_sync(&claim_token, now_unix, lease_until)
            .await?
        else {
            break;
        };
        claimed += 1;
        let synced = sync_main(state, &sync, &claim_token).await;
        finish(state, &sync, &claim_token, synced, now_unix).await;
    }
    Ok(claimed)
}

async fn finish(
    state: &AppState,
    sync: &GitHubMainSync,
    claim_token: &str,
    synced: Result<(), JobFailure>,
    now_unix: u64,
) {
    let repo_id = sync.repository_id.as_str();
    let now_unix = unix_now().map_or(now_unix, |finished| finished.max(now_unix));
    let Some(outcome) = job_outcome(synced, github_retry_at(sync.attempts, now_unix)) else {
        return;
    };
    if let GitHubJobOutcome::Failed { error, .. } | GitHubJobOutcome::RateLimited { error, .. } =
        &outcome
    {
        tracing::warn!(repo_id, attempts = sync.attempts, %error, "syncing GitHub main stopped");
    }
    let repositories = state.metadata.repositories();
    match repositories
        .finish_github_main_sync(repo_id, claim_token, &outcome, now_unix)
        .await
    {
        Ok(true) => {
            state.after_commit([AfterCommit::Wake(Wakeup::GitHubMainSyncs)]);
            announce_import_change(state, repo_id).await;
        }
        Ok(false) => {}
        Err(error) => tracing::warn!(
            repo_id,
            %error,
            "could not record a GitHub main sync; its claim will lapse"
        ),
    }
}

impl From<MainSyncStop> for JobFailure {
    fn from(stop: MainSyncStop) -> Self {
        match stop {
            MainSyncStop::Paused(reason) => Self::GiveUp(reason),
            MainSyncStop::ClaimLost => Self::Stale,
            MainSyncStop::Failed(error) => {
                let unfixable = [
                    ErrorKind::BadRequest,
                    ErrorKind::Forbidden,
                    ErrorKind::PayloadTooLarge,
                ];
                if unfixable.contains(&error.kind) {
                    Self::GiveUp(error.into_public_message())
                } else {
                    error.into()
                }
            }
        }
    }
}

async fn sync_main(
    state: &AppState,
    sync: &GitHubMainSync,
    claim_token: &str,
) -> Result<(), JobFailure> {
    let started = Instant::now();
    let mut attempt = 1;
    loop {
        let (connection, record) = authorize_sync(state, sync).await?;
        let failure = match sync_authorized(state, sync, claim_token, (&connection, &record)).await
        {
            Err(failure @ JobFailure::Conflict(_)) => failure,
            settled => return settled,
        };
        if attempt == SYNC_ATTEMPTS
            || started.elapsed() >= RESTART_WINDOW
            || !authorization_moved(state, &record).await?
        {
            return Err(failure);
        }
        tracing::info!(
            repo_id = record.id,
            attempt,
            "the repository moved during a GitHub main sync; starting over"
        );
        attempt += 1;
    }
}

async fn authorize_sync(
    state: &AppState,
    sync: &GitHubMainSync,
) -> Result<(GitHubConnection, RepoRecord), JobFailure> {
    let repo_id = sync.repository_id.as_str();
    let connected = super::connected_github(state, repo_id, sync.github_repository_id);
    let Some(connection) = connected.await? else {
        return Err(JobFailure::GiveUp(
            "This repository is no longer connected to that GitHub repository.".to_string(),
        ));
    };
    let Some(connection) = refresh_github_visibility(state, &connection).await? else {
        return Err(JobFailure::GiveUp(
            "The Scope GitHub App can no longer reach this GitHub repository.".to_string(),
        ));
    };
    if let Some(refusal) = sync.refusal(&connection) {
        return Err(JobFailure::GiveUp(refusal.to_string()));
    }
    let repositories = state.metadata.repositories();
    let Some(record) = repositories.repository_record(repo_id).await? else {
        return Err(JobFailure::Stale);
    };
    Ok((connection, record))
}

async fn sync_authorized(
    state: &AppState,
    sync: &GitHubMainSync,
    claim_token: &str,
    (connection, record): (&GitHubConnection, &RepoRecord),
) -> Result<(), JobFailure> {
    let app = state.github_app()?;
    let claim = (claim_token, sync.enabled_by.as_str());
    let syncer = GitHubMainSyncer::new(state, record, connection, claim)
        .await
        .map_err(|error| {
            if [ErrorKind::Forbidden, ErrorKind::NotFound].contains(&error.kind) {
                JobFailure::GiveUp(GITHUB_MAIN_SYNC_UNAUTHORIZED_MESSAGE.to_string())
            } else {
                error.into()
            }
        })?;
    let token = installation_token(app, connection.installation_id).await?;
    let remote = app.push_remote(&connection.github_full_name, &token);
    let mut turn = state.runtime_budgets.github_main_sync_turn().await;
    match syncer.run(remote, &mut turn).await? {
        MainSyncOutcome::Settled => Ok(()),
        MainSyncOutcome::MoreToBringIn => {
            request_github_main_sync(state, connection.github_repository_id).await?;
            Ok(())
        }
        MainSyncOutcome::Conflicted(conflict) => {
            let requested = ConflictRequest {
                state,
                record,
                connection,
                claim_token,
                user_id: &sync.enabled_by,
            };
            Err(requested.open(&syncer, *conflict).await?)
        }
    }
}

struct ConflictRequest<'a> {
    state: &'a AppState,
    record: &'a RepoRecord,
    connection: &'a GitHubConnection,
    claim_token: &'a str,
    user_id: &'a str,
}

impl ConflictRequest<'_> {
    async fn open(
        &self,
        syncer: &GitHubMainSyncer<'_>,
        conflict: GitHubConflict,
    ) -> Result<JobFailure, JobFailure> {
        let github_id = self.connection.github_repository_id;
        let repositories = self.state.metadata.repositories();
        let requests = self.state.metadata.requests();
        let changed = github_conflict_message(&conflict.paths);
        let waiting = |request: &Request, next: &str| {
            JobFailure::GiveUp(format!("{changed} {next} “{}”.", request.title))
        };
        let bound = repositories
            .github_main_conflict_request(&self.record.id, github_id, Some(&conflict.git_oid))
            .await?;
        let bound = match bound {
            Some(id) => requests.request_by_id(&id).await?.filter(|request| {
                request.state() != RequestState::Draft
                    || request.author_user_id.as_deref() == Some(self.user_id)
            }),
            None => None,
        };
        let pushed = |request: &Request| {
            let change = request.change().map_err(ApiError::from)?;
            Ok::<_, ApiError>(change.pushed_at_unix.is_some())
        };
        let holds_conflict = bound.as_ref().map(pushed).transpose()?.unwrap_or(false);
        if !holds_conflict && let Some(refusal) = syncer.conflict_refusal(&conflict) {
            return Err(JobFailure::GiveUp(format!(
                "{changed} Scope cannot open a request for this: {refusal}"
            )));
        }
        let request = match bound {
            Some(request) if request.state() == RequestState::Draft => request,
            Some(request) if request.state() == RequestState::Closed => {
                return Ok(waiting(&request, "To resolve this, reopen the request"));
            }
            Some(request) => return Ok(waiting(&request, "Resolve this in the request")),
            None => {
                self.require_claim().await?;
                self.start(&conflict.git_oid).await?
            }
        };
        if !holds_conflict {
            let claim = (self.record.id.as_str(), self.claim_token);
            if !repositories
                .bind_github_main_conflict(claim, github_id, &conflict.git_oid, &request.id)
                .await?
            {
                return Err(JobFailure::Stale);
            }
            let full_name = &self.connection.github_full_name;
            let description = github_conflict_description(full_name, &conflict.paths);
            self.describe(&request, description).await?;
            syncer.upload_conflict(&request.id, conflict).await?;
        }
        self.require_claim().await?;
        self.submit(&request).await?;
        Ok(waiting(&request, "Resolve this in the request"))
    }

    async fn require_claim(&self) -> Result<(), JobFailure> {
        let repositories = self.state.metadata.repositories();
        match repositories
            .holds_github_main_sync(&self.record.id, self.claim_token)
            .await?
        {
            true => Ok(()),
            false => Err(JobFailure::Stale),
        }
    }

    async fn context(&self) -> Result<RepositoryAccessContext, ApiError> {
        self.state
            .metadata
            .repositories()
            .repository_access(
                &self.record.owner_handle,
                &self.record.name,
                Some(self.user_id),
            )
            .await?
            .ok_or_else(|| ApiError::not_found("repository not found"))
    }

    async fn start(&self, git_oid: &str) -> Result<Request, ApiError> {
        let context = self.context().await?;
        let view = context.views.full().clone();
        let main_oid = self
            .state
            .metadata
            .repositories()
            .repository_main_oid_for_view(&context, &view)
            .await?
            .ok_or_else(|| ApiError::conflict("Scope main is empty"))?;
        let id = generate_prefixed_id("req")?;
        let input = StartRequestInput {
            repo_id: self.record.id.clone(),
            name: github_conflict_request_name(git_oid, &id),
            id,
            author_user_id: self.user_id.to_string(),
            title: Some(GITHUB_MAIN_CONFLICT_TITLE.to_string()),
            description_markdown: None,
            author_role: request_actor_role(context.access.clone()),
            author_view: view.clone(),
            view,
            base: RequestBase::Main {
                review_base_oid: main_oid.clone(),
            },
            main_ancestor_oid: main_oid,
            event_id: generate_prefixed_id("event_request_started")?,
            now_unix: unix_now()?,
        };
        let incarnation = context.incarnation();
        lifecycle::start_request(
            self.state,
            &incarnation,
            Default::default(),
            input,
            EventSource::Api,
        )
        .await
        .map(|started| started.request)
    }

    async fn describe(&self, request: &Request, description: String) -> Result<(), ApiError> {
        if request.description_markdown == description {
            return Ok(());
        }
        let input = EditRequestIdentityInput {
            request_id: request.id.clone(),
            actor_user_id: self.user_id.to_string(),
            event_id: generate_prefixed_id("event_request_identity_edited")?,
            title: None,
            description_markdown: Some(description),
            expected_description_markdown: None,
            now_unix: unix_now()?,
        };
        let context = self.context().await?;
        lifecycle::edit_request_identity(self.state, &context, input)
            .await
            .map(drop)
    }

    async fn submit(&self, request: &Request) -> Result<(), ApiError> {
        let context = self.context().await?;
        lifecycle::submit_request(
            self.state,
            &context,
            request,
            self.user_id,
            EventSource::Api,
        )
        .await
        .map(drop)
    }
}
