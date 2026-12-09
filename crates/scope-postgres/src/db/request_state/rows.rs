use super::*;
use crate::db::joined_rows::{joined, prefixed_columns};
use scope_domain::repository::access::repository_access_for_user_id;
use sea_orm::{ConnectionTrait, DatabaseBackend, FromQueryResult, QueryResult, Statement};

pub(super) struct StateRow(QueryResult);

#[tracing::instrument(name = "request_state_row", skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "load"))]
pub(super) async fn load<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    request_id: &str,
    viewer_user_id: Option<&str>,
    files_probe: Option<(String, Vec<String>)>,
) -> Result<StateRow, PostgresError> {
    let probes_files = files_probe.is_some();
    let (digest, zones) = files_probe.unwrap_or_default();
    conn.query_one_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        state_sql(),
        [
            request_id.into(),
            repo_id.into(),
            viewer_user_id.into(),
            probes_files.into(),
            digest.into(),
            zones.into(),
        ],
    ))
    .await?
    .map(StateRow)
    .ok_or_else(|| PostgresError::internal_message("Postgres did not return a row"))
}

impl StateRow {
    pub(super) fn files_probe(&self) -> &QueryResult {
        &self.0
    }

    pub(super) fn request_found(&self) -> Result<bool, PostgresError> {
        joined(&self.0, "r_id")
    }

    pub(super) fn request(&self) -> Result<Request, PostgresError> {
        entities::request::Model::from_query_result(&self.0, "r_")?.try_into_domain()
    }

    pub(super) fn is_invitee(&self) -> Result<bool, PostgresError> {
        Ok(self.0.try_get("", "is_invitee")?)
    }

    pub(super) fn names_requests(&self) -> Result<bool, PostgresError> {
        Ok(self.0.try_get("", "names_requests")?)
    }

    pub(super) fn evaluation(&self) -> Result<Option<RequestCheckEvaluation>, PostgresError> {
        if !joined(&self.0, "e_id")? {
            return Ok(None);
        }
        entities::request_check_evaluation::Model::from_query_result(&self.0, "e_")?
            .try_into_domain()
            .map(Some)
    }

    pub(super) fn revision(&self) -> Result<Option<RequestRevision>, PostgresError> {
        if !joined(&self.0, "v_id")? {
            return Ok(None);
        }
        entities::request_revision::Model::from_query_result(&self.0, "v_")?
            .try_into_domain()
            .map(Some)
    }

    pub(super) fn auto_merge(&self) -> Result<Option<RequestAutoMergeIntent>, PostgresError> {
        if !joined(&self.0, "a_id")? {
            return Ok(None);
        }
        entities::request_auto_merge_intent::Model::from_query_result(&self.0, "a_")?
            .try_into_domain()
            .map(Some)
    }

    pub(super) fn auto_merge_actor_access(
        &self,
        repository: &RepositoryAccessContext,
        intent: Option<&RequestAutoMergeIntent>,
    ) -> Result<Option<RepositoryAccess>, PostgresError> {
        let Some(intent) = intent.filter(|intent| intent.is_active()) else {
            return Ok(None);
        };
        let permissions = if joined(&self.0, "m_repo_id")? {
            Some(
                entities::repository_member::Model::from_query_result(&self.0, "m_")?
                    .try_into_domain()?
                    .permissions,
            )
        } else {
            None
        };
        Ok(Some(repository_access_for_user_id(
            &repository.record.owner_user_id,
            repository.record.lifecycle_state,
            permissions,
            &intent.actor_user_id,
            &repository.views,
        )))
    }

    pub(super) fn users(&self) -> Result<BTreeMap<String, UserAccount>, PostgresError> {
        let mut users = BTreeMap::new();
        for prefix in ["viewer_", "actor_", "author_", "claimer_", "asker_"] {
            if joined(&self.0, &format!("{prefix}id"))? {
                let user = entities::user::Model::from_query_result(&self.0, prefix)?.into_domain();
                users.insert(user.id.clone(), user);
            }
        }
        Ok(users)
    }

    pub(super) fn native_frontiers(
        &self,
    ) -> Result<Vec<crate::db::native_vcs::Frontier>, PostgresError> {
        crate::db::native_vcs::frontiers_from_json(self.0.try_get("", "native_frontiers")?)
    }

    pub(super) fn claimer_user_id(&self) -> Result<Option<String>, PostgresError> {
        Ok(self.0.try_get("", "claim_claimer_user_id")?)
    }
}

fn state_sql() -> &'static str {
    static SQL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SQL.get_or_init(|| {
        format!(
            "WITH probe AS MATERIALIZED (SELECT {}) SELECT probe.*, state.* FROM probe LEFT JOIN LATERAL (
            SELECT {}, {}, {}, {}, {}, {}, {}, {}, {}, {},
            claim.claimer_user_id AS claim_claimer_user_id,
            {} AS native_frontiers,
            EXISTS (SELECT 1 FROM scope_request_invitees invitee
                    WHERE invitee.request_id = request.id AND invitee.user_id = $3) AS is_invitee,
            (request.close_named_request_id IS NOT NULL
             OR EXISTS (SELECT 1 FROM scope_request_links link
                        WHERE request.id IN (link.resolving_request_id, link.resolved_request_id))
            ) AS names_requests
         FROM scope_requests request
         LEFT JOIN scope_request_check_evaluations evaluation
           ON evaluation.id = request.current_check_evaluation_id
          AND evaluation.request_id = request.id AND evaluation.head_oid = request.head_oid
         LEFT JOIN LATERAL (
             SELECT * FROM scope_request_revisions WHERE request_id = request.id
             ORDER BY position DESC, id DESC LIMIT 1
         ) revision ON TRUE
         LEFT JOIN LATERAL (
             SELECT * FROM scope_request_auto_merge_intents WHERE request_id = request.id
             ORDER BY created_position DESC, created_at_unix DESC, id DESC LIMIT 1
         ) intent ON TRUE
         LEFT JOIN scope_users viewer ON viewer.id = $3
         LEFT JOIN scope_users actor ON actor.id = intent.actor_user_id
         LEFT JOIN scope_users author ON author.id = request.author_user_id
         LEFT JOIN scope_request_claims claim ON claim.request_id = request.id
         LEFT JOIN scope_users claimer ON claimer.id = claim.claimer_user_id
         LEFT JOIN scope_users asker ON asker.id = request.asker_user_id
         LEFT JOIN scope_repositories repo ON repo.id = request.repo_id
         LEFT JOIN scope_repository_members member ON member.repo_id = request.repo_id
           AND member.user_id = intent.actor_user_id AND member.user_id <> repo.owner_user_id
           AND intent.status = 'Active'
         WHERE request.id = $1 AND request.repo_id = $2
           AND (NOT $4 OR probe.files_stale OR probe.files_present)
         OFFSET 0
         ) state ON TRUE",
            crate::db::native_vcs::files_probe_columns("$4", "$2", "$5", "$6"),
            prefixed_columns::<entities::request::Column>("request", "r_"),
            prefixed_columns::<entities::request_check_evaluation::Column>("evaluation", "e_"),
            prefixed_columns::<entities::request_revision::Column>("revision", "v_"),
            prefixed_columns::<entities::request_auto_merge_intent::Column>("intent", "a_"),
            prefixed_columns::<entities::user::Column>("viewer", "viewer_"),
            prefixed_columns::<entities::user::Column>("actor", "actor_"),
            prefixed_columns::<entities::user::Column>("author", "author_"),
            prefixed_columns::<entities::user::Column>("claimer", "claimer_"),
            prefixed_columns::<entities::user::Column>("asker", "asker_"),
            prefixed_columns::<entities::repository_member::Column>("member", "m_"),
            crate::db::native_vcs::REPOSITORY_FRONTIERS_JSON,
        )
    })
}
