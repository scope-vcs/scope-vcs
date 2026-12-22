use super::RequestTransaction;
use crate::{
    db::{
        RepositoryStore,
        request_invitees::request_is_invitee,
        request_rows::request_by_id,
        sql::{IntColExt, PgConnExt, RowExt},
    },
    error::PostgresError,
};
use scope_domain::requests::{
    RequestViewer, attachments::request_attachment_references, request_policy,
};
use sea_orm::DatabaseTransaction;
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Default)]
pub struct RequestPresentationRead {
    pub version: u64,
    pub revision_id: Option<String>,
    pub presentation: Option<Value>,
}

impl RepositoryStore {
    pub async fn request_presentation(
        &self,
        repo_id: &str,
        request_id: &str,
        viewer_user_id: Option<&str>,
    ) -> Result<RequestPresentationRead, PostgresError> {
        let (tx, repo) = self
            .begin_read_access_snapshot(repo_id, viewer_user_id)
            .await?
            .ok_or_else(|| PostgresError::not_found("repo not found"))?;
        let request = request_by_id(&tx, request_id)
            .await?
            .filter(|request| request.repo_id == repo.record.id)
            .ok_or_else(|| PostgresError::not_found("request not found"))?;
        let invited = match viewer_user_id {
            Some(id) => request_is_invitee(&tx, request_id, id).await?,
            None => false,
        };
        let viewer = RequestViewer::new(repo.access, viewer_user_id, invited);
        let policy = request_policy(&request, viewer, &repo.views);
        if !policy.exact_visible {
            return Err(PostgresError::not_found("request not found"));
        }
        let result = if request.change.is_some() && !policy.change_visible {
            RequestPresentationRead::default()
        } else {
            current(&tx, request_id, true).await?
        };
        tx.commit().await?;
        Ok(result)
    }
}

async fn current(
    tx: &DatabaseTransaction,
    request_id: &str,
    include_content: bool,
) -> Result<RequestPresentationRead, PostgresError> {
    let row = tx
        .pg_one(
            "SELECT COALESCE(p.version, 0) + lifecycle.transitions AS version, r.id AS revision_id,
                    CASE WHEN $2 AND p.revision_id IS NOT DISTINCT FROM r.id
                              AND lifecycle.transitions = 0
                         THEN p.presentation END AS presentation
             FROM scope_requests q
             LEFT JOIN (SELECT id FROM scope_request_revisions WHERE request_id = $1
                        ORDER BY position DESC, id DESC LIMIT 1) r ON TRUE
             LEFT JOIN (SELECT * FROM scope_request_presentations WHERE request_id = $1
                        ORDER BY version DESC LIMIT 1) p ON TRUE
             CROSS JOIN LATERAL (
                 SELECT count(*) AS transitions FROM scope_request_events
                 WHERE request_id = $1 AND position > COALESCE(p.position, 0)
                   AND kind IN ('ChangeAttached', 'WorkReleased')
             ) lifecycle
             WHERE q.id = $1",
            [request_id.into(), include_content.into()],
        )
        .await?
        .ok_or_else(|| PostgresError::not_found("request not found"))?;
    Ok(RequestPresentationRead {
        version: row.u64("version", "presentation version")?,
        revision_id: row.col("revision_id")?,
        presentation: row.col("presentation")?,
    })
}

impl RequestTransaction {
    pub async fn publish_presentation(
        &self,
        expected_version: u64,
        expected_revision_id: Option<&str>,
        presentation: Option<Value>,
        media: &BTreeSet<&str>,
        now_unix: u64,
    ) -> Result<u64, PostgresError> {
        let policy = self.actor().policy(&self.request, &self.actor_user_id);
        if !policy.exact_visible || (self.request.change.is_some() && !policy.change_visible) {
            return Err(PostgresError::not_found("request not found"));
        }
        if !policy.permissions.can_edit_identity {
            return Err(PostgresError::permission_denied(
                "request edit access required",
            ));
        }
        if !media.is_empty() {
            let kept = request_attachment_references(&self.request.description_markdown)?;
            if let Some(id) = media.iter().find(|id| !kept.contains(**id)) {
                return Err(PostgresError::invalid_input(format!(
                    "Add attachment {id} to the request description before placing it in the presentation"
                )));
            }
        }
        let latest = current(&self.tx, &self.request.id, false).await?;
        if latest.version != expected_version
            || latest.revision_id.as_deref() != expected_revision_id
        {
            return Err(PostgresError::conflict(
                "request presentation or revision changed",
            ));
        }
        let version = latest.version + 1;
        self.tx.pg_run(
            "WITH changed AS (
                 UPDATE scope_requests SET activity_version = activity_version + 1,
                        updated_at_unix = $6 WHERE id = $1
                 RETURNING id, activity_version
             )
             INSERT INTO scope_request_presentations
                 (request_id, position, version, revision_id, presentation, actor_user_id, created_at_unix)
             SELECT id, activity_version, $2, $3, $4, $5, $6 FROM changed",
            [
                self.request.id.as_str().into(),
                version.to_i64("presentation version")?.into(),
                latest.revision_id.into(),
                presentation.into(),
                self.actor_user_id.as_str().into(),
                now_unix.to_i64("presentation time")?.into(),
            ],
        ).await?;
        Ok(version)
    }
}
