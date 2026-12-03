use crate::{error::ApiError, git::batch_reader::BlobRead, state::AppState};
use scope_domain::{
    content::SourceBlob, content_ref::ContentRef, repository::RepositoryIncarnation,
    repository::git::GitHead,
};
use scope_storage::source_blob_bytes;
use std::{path::Path, time::Instant};

pub(crate) async fn source_content_bytes(
    state: &AppState,
    blob: &SourceBlob,
    git_source: Option<(RepositoryIncarnation, &GitHead)>,
) -> Result<Vec<u8>, ApiError> {
    if !matches!(blob.content_ref, ContentRef::GitBlob { .. }) {
        return Ok(stored_content_bytes(state, blob).await?);
    }
    let (repository_id, head) = git_source.ok_or_else(|| {
        ApiError::internal_message("Git blob content requires an accepted main head")
    })?;
    let repo = state
        .repository_engine
        .materialize_repository(state, &repository_id, head)
        .await?;
    let state = state.clone();
    let blob = blob.clone();
    let parent_span = tracing::Span::current();
    tokio::task::spawn_blocking(move || {
        let _entered = parent_span.enter();
        source_content_bytes_from_repo(&state, &blob, Some(repo.as_ref()))
    })
    .await
    .map_err(|error| ApiError::internal_message(format!("Git blob read task failed: {error}")))?
}

async fn stored_content_bytes(
    state: &AppState,
    blob: &SourceBlob,
) -> Result<Vec<u8>, scope_storage::ObjectStoreError> {
    source_blob_bytes(state.object_store.as_ref(), blob, usize::MAX).await
}

pub(crate) fn source_content_bytes_from_repo(
    state: &AppState,
    blob: &SourceBlob,
    git_repo: Option<&Path>,
) -> Result<Vec<u8>, ApiError> {
    let ContentRef::GitBlob {
        git_oid: content_oid,
    } = &blob.content_ref
    else {
        return Ok(crate::git::blocking::block_on(stored_content_bytes(
            state, blob,
        ))?);
    };
    if content_oid != &blob.git_oid {
        return Err(ApiError::internal_message(
            "Git blob identity does not match persisted OID",
        ));
    }
    let repo = git_repo.ok_or_else(|| {
        ApiError::internal_message("Git blob content requires a materialized source repository")
    })?;
    let started_at = Instant::now();
    let read =
        state
            .repository_engine
            .blob_readers()
            .read_blob(repo, &blob.git_oid, blob.size_bytes);
    let actual_size_bytes = match &read {
        Ok(BlobRead::Content(bytes)) => bytes.len() as u64,
        Ok(BlobRead::TooLarge { size_bytes }) => *size_bytes,
        Err(_) => 0,
    };
    tracing::info!(
        operation = "cat_file",
        duration_ms = started_at.elapsed().as_millis(),
        git_oid = blob.git_oid,
        expected_size_bytes = blob.size_bytes,
        actual_size_bytes,
        success = actual_size_bytes == blob.size_bytes && matches!(read, Ok(BlobRead::Content(_))),
        "Git content read completed"
    );
    match read? {
        BlobRead::TooLarge { .. } => Err(ApiError::payload_too_large(format!(
            "reading Git blob content exceeded {} bytes",
            blob.size_bytes
        ))),
        BlobRead::Content(bytes) if bytes.len() as u64 != blob.size_bytes => {
            Err(ApiError::internal_message(format!(
                "Git blob {} size did not match persisted metadata",
                blob.git_oid
            )))
        }
        BlobRead::Content(bytes) => Ok(bytes),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        git::command::{git_stdout_text, run_git},
        state::AppState,
    };
    use axum::http::StatusCode;
    use std::fs;

    #[tokio::test]
    async fn git_blob_reads_stop_at_the_persisted_size() {
        let state = AppState::test_state();
        let repo = tempfile::tempdir().unwrap();
        run_git(
            None,
            &["init", "-q", repo.path().to_str().unwrap()],
            "initializing blob test repository",
        )
        .unwrap();
        fs::write(repo.path().join("file.txt"), b"twelve bytes").unwrap();
        let git_oid = git_stdout_text(
            repo.path(),
            &["hash-object", "-w", "file.txt"],
            "hashing blob test file",
        )
        .unwrap()
        .trim()
        .to_string();
        let blob = |size_bytes| SourceBlob {
            content_ref: ContentRef::git_blob(git_oid.clone()),
            sha256: "a".repeat(64),
            git_oid: git_oid.clone(),
            git_file_mode: "100644".to_string(),
            size_bytes,
        };

        assert_eq!(
            source_content_bytes_from_repo(&state, &blob(12), Some(repo.path())).unwrap(),
            b"twelve bytes"
        );
        let error =
            source_content_bytes_from_repo(&state, &blob(5), Some(repo.path())).unwrap_err();
        assert_eq!(error.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }
}
