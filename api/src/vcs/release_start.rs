use super::{access::NativeRepo, git_export, rebuild};
use crate::{error::ApiError, persistence::unix_now, state::AppState};
use axum::body::Bytes;
use futures_util::{StreamExt as _, stream};
use scope_domain::views::ViewId;
use std::time::{Duration, Instant};
use tokio::{io::AsyncReadExt as _, task::JoinHandle};

const TIME_LIMIT: Duration = Duration::from_secs(10);
const MAX_REPOSITORIES: u64 = 3;
const PREPARED_AT_ONCE: usize = 2;
const RECENT: Duration = Duration::from_secs(24 * 60 * 60);
const LAST_PREPARED: &str = "vcs/last-prepared-deployment";
const DEPLOYMENT_ID: &str = "RAILWAY_DEPLOYMENT_ID";

impl AppState {
    pub fn prepare_recent_repositories(&self) -> JoinHandle<()> {
        let state = self.clone();
        tokio::spawn(async move {
            if let Ok(deployment) = std::env::var(DEPLOYMENT_ID)
                && state.runtime_role.serves_api()
            {
                state.prepare_for_release(&deployment, TIME_LIMIT).await;
            }
        })
    }

    pub(crate) async fn prepare_for_release(&self, deployment: &str, limit: Duration) -> usize {
        let started = Instant::now();
        let (state, deployment) = (self.clone(), deployment.to_owned());
        let mut preparing =
            tokio::spawn(async move { prepare_once(&state, &deployment, started + limit).await });
        let outcome = tokio::time::timeout(limit, &mut preparing).await;
        preparing.abort();
        let elapsed_ms = started.elapsed().as_millis();
        match outcome {
            Ok(Ok(Ok(prepared))) => {
                tracing::info!(prepared, elapsed_ms, "prepared recent Git repositories");
                return prepared;
            }
            Ok(Ok(Err(error))) => {
                let error = error.operator_diagnostic();
                tracing::warn!(
                    error,
                    elapsed_ms,
                    "could not prepare recent Git repositories"
                );
            }
            Ok(Err(error)) => {
                tracing::warn!(%error, elapsed_ms, "preparing recent Git repositories stopped");
            }
            Err(_) => tracing::warn!(elapsed_ms, "ran out of time preparing Git repositories"),
        }
        0
    }
}

async fn prepare_once(
    state: &AppState,
    deployment: &str,
    deadline: Instant,
) -> Result<usize, ApiError> {
    if last_prepared(state).await.as_deref() == Some(deployment.as_bytes()) {
        return Ok(0);
    }
    let marker = Bytes::from(deployment.to_owned());
    state
        .object_backend
        .put(LAST_PREPARED, marker)
        .await
        .map_err(ApiError::internal)?;
    let since = unix_now()?.saturating_sub(RECENT.as_secs());
    let recent = state
        .metadata
        .native_vcs()
        .recent_git_views(since, MAX_REPOSITORIES)
        .await?;
    let prepared = stream::iter(recent)
        .map(|(owner, name, view, changed_at)| async move {
            prepare(state, (&owner, &name), (&view, changed_at), deadline)
                .await
                .inspect_err(|error| {
                    tracing::warn!(
                        error = error.operator_diagnostic(),
                        "skipped preparing a recent Git repository"
                    );
                })
                .is_ok()
        })
        .buffer_unordered(PREPARED_AT_ONCE)
        .filter(|prepared| std::future::ready(*prepared))
        .count()
        .await;
    Ok(prepared)
}

async fn last_prepared(state: &AppState) -> Option<Vec<u8>> {
    let mut marker = Vec::new();
    let read = state.object_backend.read(LAST_PREPARED).await.ok()?;
    read.take(128).read_to_end(&mut marker).await.ok()?;
    Some(marker)
}

async fn prepare(
    state: &AppState,
    (owner, name): (&str, &str),
    (view, changed_at): (&ViewId, u64),
    deadline: Instant,
) -> Result<(), ApiError> {
    let source = state
        .metadata
        .repositories()
        .git_read_source(owner, name, None)
        .await?;
    let Some(source) = source else {
        return Ok(());
    };
    let repo = NativeRepo::from_record(&source.context.record, source.repo_config, view);
    if !rebuild::is_current(state, &repo).await? {
        return Ok(());
    }
    let unused = Duration::from_secs(unix_now()?.saturating_sub(changed_at));
    let used = Instant::now()
        .checked_sub(unused)
        .unwrap_or_else(Instant::now);
    git_export::prepare_main(state, &repo, (used, deadline)).await
}
