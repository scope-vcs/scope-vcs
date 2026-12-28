use super::{
    request_access::request_policy_for_user,
    request_revision_rows::current_revision_ids,
    request_rows::request_by_id,
    sql::{PgConnExt, RowExt},
};
use crate::error::PostgresError;
use scope_domain::{
    repository::access::RepositoryAccessContext,
    requests::{
        ApproachRevisions, Request, RequestBase, RequestState, StartRequestInput,
        ensure_named_requests_within_limit,
    },
};
use sea_orm::ConnectionTrait;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct StartRequestLinks {
    pub resolves: Vec<String>,
    pub alternative_to: Option<String>,
    pub derived_from: Vec<(String, String)>,
    pub infer_base: bool,
}

pub(super) async fn member_ids(
    conn: &impl ConnectionTrait,
    request_id: &str,
) -> Result<Vec<String>, PostgresError> {
    conn.pg_all(
        "SELECT peer.request_id FROM scope_request_approaches own
         JOIN scope_request_approaches peer USING (group_id)
         WHERE own.request_id = $1 ORDER BY peer.request_id",
        [request_id.into()],
    )
    .await?
    .iter()
    .map(|row| row.col("request_id"))
    .collect()
}

pub(super) async fn ensure_independent_stack(
    conn: &impl ConnectionTrait,
    request_id: &str,
    ancestors: &[Request],
) -> Result<(), PostgresError> {
    let parents = ancestors
        .iter()
        .map(|parent| parent.id.clone())
        .collect::<Vec<_>>();
    let conflict = conn.pg_one(
        "WITH RECURSIVE subtree(id) AS (
            SELECT $1::text
            UNION
            SELECT child.id::text FROM scope_requests child JOIN subtree ON child.parent_request_id = subtree.id
            WHERE child.closed_at_unix IS NULL AND child.merged_at_unix IS NULL
        )
        SELECT 1 FROM scope_request_approaches parent
        JOIN scope_request_approaches peer USING (group_id)
        JOIN subtree ON subtree.id = peer.request_id
        WHERE parent.request_id = ANY($2::text[]) LIMIT 1",
        [request_id.into(), parents.into()],
    ).await?;
    if conflict.is_some() {
        return Err(PostgresError::conflict(
            "an approach cannot depend on a competing approach",
        ));
    }
    Ok(())
}

pub(super) async fn revisions(
    conn: &impl ConnectionTrait,
    request_id: &str,
) -> Result<BTreeMap<String, ApproachRevisions>, PostgresError> {
    conn.pg_all(
        "SELECT peer.request_id, source.revision_id,
                (SELECT id FROM scope_request_revisions WHERE request_id = peer.request_id
                 ORDER BY position DESC, id DESC LIMIT 1) AS current_id
         FROM scope_request_approaches own
         JOIN scope_request_approaches peer USING (group_id)
         LEFT JOIN scope_request_sources source
           ON source.request_id = own.request_id AND source.source_id = peer.request_id
         WHERE own.request_id = $1 AND peer.request_id <> $1",
        [request_id.into()],
    )
    .await?
    .iter()
    .map(|row| {
        Ok((
            row.col("request_id")?,
            ApproachRevisions {
                current: row.col("current_id")?,
                source: row.col("revision_id")?,
            },
        ))
    })
    .collect()
}

async fn open_peer(
    conn: &impl ConnectionTrait,
    repo: &RepositoryAccessContext,
    input: &StartRequestInput,
    id: &str,
) -> Result<Request, PostgresError> {
    let peer = request_by_id(conn, id)
        .await?
        .filter(|request| request.repo_id == input.repo_id)
        .ok_or_else(|| PostgresError::not_found("request not found"))?;
    if !request_policy_for_user(conn, repo, &peer, &input.author_user_id)
        .await?
        .change_visible
    {
        return Err(PostgresError::not_found("request not found"));
    }
    if !repo.access.is_maintainer() {
        return Err(PostgresError::permission_denied(
            "only maintainers may start an alternative",
        ));
    }
    if peer.view != input.view || peer.state() != RequestState::Open {
        return Err(PostgresError::conflict(
            "choose an open request in the same view",
        ));
    }
    Ok(peer)
}

impl StartRequestLinks {
    pub(super) async fn prepare(
        &self,
        conn: &impl ConnectionTrait,
        repo: &RepositoryAccessContext,
        input: &mut StartRequestInput,
    ) -> Result<(), PostgresError> {
        ensure_named_requests_within_limit(self.derived_from.len())?;
        if let Some(id) = &self.alternative_to {
            let peer = open_peer(conn, repo, input, id).await?;
            let base = &peer.change()?.base;
            if self.infer_base && matches!(base, RequestBase::Request { .. }) {
                input.base = base.clone();
            }
        } else if !self.derived_from.is_empty() {
            return Err(PostgresError::invalid_input(
                "source revisions require an alternative",
            ));
        }
        Ok(())
    }

    pub(super) async fn validate_locked(
        &self,
        conn: &impl ConnectionTrait,
        repo: &RepositoryAccessContext,
        input: &StartRequestInput,
    ) -> Result<(), PostgresError> {
        let Some(id) = &self.alternative_to else {
            return Ok(());
        };
        let peer = open_peer(conn, repo, input, id).await?;
        let base = &peer.change()?.base;
        if input.base.parent_request_id() != base.parent_request_id() {
            return Err(PostgresError::conflict(
                "approaches must start from the same parent",
            ));
        }
        let mut members = member_ids(conn, id).await?;
        if members.is_empty() {
            members.push(id.clone());
        }
        ensure_named_requests_within_limit(members.len() + 1)?;
        let mut sources = BTreeSet::new();
        for (source, _) in &self.derived_from {
            if !members.contains(source) || !sources.insert(source.clone()) {
                return Err(PostgresError::conflict(
                    "choose distinct approaches to this request",
                ));
            }
            open_peer(conn, repo, input, source).await?;
        }
        let latest = current_revision_ids(conn, &sources.into_iter().collect::<Vec<_>>()).await?;
        if self
            .derived_from
            .iter()
            .any(|(source, revision)| latest.get(source) != Some(revision))
        {
            return Err(PostgresError::conflict(
                "a source changed; review its latest revision",
            ));
        }
        Ok(())
    }

    pub(super) async fn insert(
        &self,
        conn: &impl ConnectionTrait,
        request_id: &str,
    ) -> Result<(), PostgresError> {
        let Some(id) = &self.alternative_to else {
            return Ok(());
        };
        conn.pg_run(
            "INSERT INTO scope_request_approaches (request_id, group_id)
            VALUES ($1, $1) ON CONFLICT (request_id) DO NOTHING",
            [id.as_str().into()],
        )
        .await?;
        conn.pg_run(
            "INSERT INTO scope_request_approaches (request_id, group_id)
            SELECT $1, group_id FROM scope_request_approaches WHERE request_id = $2",
            [request_id.into(), id.as_str().into()],
        )
        .await?;
        for (source, revision) in &self.derived_from {
            conn.pg_run(
                "INSERT INTO scope_request_sources (request_id, source_id, revision_id)
                VALUES ($1, $2, $3)",
                [
                    request_id.into(),
                    source.as_str().into(),
                    revision.as_str().into(),
                ],
            )
            .await?;
        }
        Ok(())
    }
}
