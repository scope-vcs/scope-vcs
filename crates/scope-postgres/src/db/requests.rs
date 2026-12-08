use super::{
    RequestStore, acquire_aggregate_lock,
    request_access::{
        authorize_start_request, ensure_user_exists, lock_request_repository, repo_by_id,
        request_actor,
    },
    request_auto_merge::{
        automatic_event_id, lock_active_intent_for_request, persist_auto_merge_stop,
    },
    request_revision_rows::insert_revision,
    request_rows::{
        insert_request_event_row, insert_request_row, latest_request_events, public_draft_count,
        request_by_id, request_by_name, request_event_by_id, request_events_after_position,
        request_events_by_request_id, request_list_page, requests_by_repo_id, save_request_row,
    },
};
use crate::db::locks::{RepositoryLock, lock_repository};
use sea_orm::{EntityTrait, QuerySelect, TransactionTrait};
use {
    crate::error::PostgresError,
    scope_domain::repository::git::{GitPoolPackOwner, RequestPackScope},
    scope_domain::requests::{
        RecordRequestRevisionInput, RecordWorkingRequestUploadInput, Request,
        RequestAutoMergeStopReason, RequestEvent, RequestRevisionMutation, StartRequestFacts,
        StartRequestInput, StartRequestMutation, WorkingRequestUploadMutation,
        record_request_revision, record_working_request_upload, start_request,
        stop_request_auto_merge,
    },
};

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_list_page"))]
    pub async fn request_list_page(
        &self,
        input: super::RequestListPageQuery<'_>,
    ) -> Result<Vec<super::RequestListRow>, PostgresError> {
        request_list_page(self.db.as_ref(), input).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_by_id"))]
    pub async fn request_by_id(&self, request_id: &str) -> Result<Option<Request>, PostgresError> {
        request_by_id(self.db.as_ref(), request_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_by_name"))]
    pub async fn request_by_name(
        &self,
        repo_id: &str,
        request_name: &str,
    ) -> Result<Option<Request>, PostgresError> {
        request_by_name(self.db.as_ref(), repo_id, request_name).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "requests_by_repo_id"))]
    pub async fn requests_by_repo_id(&self, repo_id: &str) -> Result<Vec<Request>, PostgresError> {
        requests_by_repo_id(self.db.as_ref(), repo_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_events_by_request_id"))]
    pub async fn request_events_by_request_id(
        &self,
        request_id: &str,
    ) -> Result<Vec<RequestEvent>, PostgresError> {
        request_events_by_request_id(self.db.as_ref(), request_id).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "request_events_after_position"))]
    pub async fn request_events_after_position(
        &self,
        request_id: &str,
        after_position: u64,
        limit: u64,
    ) -> Result<Vec<RequestEvent>, PostgresError> {
        request_events_after_position(self.db.as_ref(), request_id, after_position, limit).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "latest_request_events"))]
    pub async fn latest_request_events(
        &self,
        request_id: &str,
        limit: u64,
    ) -> Result<Vec<RequestEvent>, PostgresError> {
        latest_request_events(self.db.as_ref(), request_id, limit).await
    }

    pub async fn start_request(
        &self,
        input: StartRequestInput,
    ) -> Result<StartRequestMutation, PostgresError> {
        self.start_request_resolving(input, &[]).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "start_request"))]
    pub async fn start_request_resolving(
        &self,
        input: StartRequestInput,
        resolves: &[String],
    ) -> Result<StartRequestMutation, PostgresError> {
        let tx = self.db.begin().await?;
        lock_repository(&tx, &input.repo_id, RepositoryLock::Work).await?;
        acquire_aggregate_lock(&tx, "request-start", &input.repo_id).await?;
        let mut graph_ids = super::request_stack::ancestry(&tx, &input.base)
            .await?
            .into_iter()
            .map(|request| request.id)
            .collect::<std::collections::BTreeSet<_>>();
        graph_ids.insert(input.id.clone());
        for id in graph_ids {
            acquire_aggregate_lock(&tx, "request", &id).await?;
        }
        ensure_user_exists(&tx, &input.author_user_id).await?;
        let repo = repo_by_id(&tx, &input.repo_id, &input.author_user_id).await?;
        let mut input = authorize_start_request(&repo, input)?;
        let stack_depth = super::request_stack::validate_start(&tx, &mut input, &repo).await?;

        let facts = StartRequestFacts {
            stack_depth,
            request_id_exists: request_by_id(&tx, &input.id).await?.is_some(),
            request_name_exists: request_by_name(&tx, &input.repo_id, &input.name)
                .await?
                .is_some(),
            public_working_request_count: public_draft_count(
                &tx,
                &input.repo_id,
                &input.author_user_id,
            )
            .await?,
        };
        let author_user_id = input.author_user_id.clone();
        let mut mutation = start_request(facts, input, &repo.views)?;
        if let Some(parent) = super::request_stack::ancestry(&tx, &mutation.request.change()?.base)
            .await?
            .first()
        {
            mutation.request = scope_domain::requests::refresh_request_stack(
                mutation.request,
                Some(parent),
                scope_domain::requests::RequestParentGitFacts {
                    parent_contains_pin: true,
                    ancestor_blocked: parent.change()?.stack_status.requires_restack(),
                    integration_conflict: false,
                },
                mutation.event.created_at_unix,
            )?
            .request;
        }
        insert_request_row(&tx, &mutation.request, &repo.views).await?;
        insert_request_event_row(&tx, &mutation.event).await?;
        super::request_links::link_started_request(
            &tx,
            &repo,
            &mutation.request,
            &author_user_id,
            resolves,
        )
        .await?;
        tx.commit().await?;
        Ok(mutation)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "record_working_request_upload"))]
    pub async fn record_working_request_upload(
        &self,
        input: RecordWorkingRequestUploadInput,
    ) -> Result<WorkingRequestUploadMutation, PostgresError> {
        let tx = self.db.begin().await?;
        let (repo, request) =
            lock_request_repository(&tx, &input.request_id, &input.actor_user_id).await?;
        ensure_user_exists(&tx, &input.actor_user_id).await?;
        let actor = request_actor(&tx, &repo, &request, &input.actor_user_id).await?;
        let mutation = record_working_request_upload(request, actor, input)?;
        save_request_row(&tx, &mutation.request).await?;
        tx.commit().await?;
        Ok(mutation)
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "record_request_revision"))]
    pub async fn record_request_revision(
        &self,
        input: RecordRequestRevisionInput,
    ) -> Result<RequestRevisionMutation, PostgresError> {
        let observed = self.observed_request(&input.request_id).await?;
        self.publish_request_revision(
            input,
            ObservedRevisionBase {
                repo_id: &observed.repo_id,
                base_version: observed.change()?.base_version,
            },
            None,
            Vec::new(),
            None,
            None,
        )
        .await
    }

    pub async fn record_request_revision_with_stack(
        &self,
        input: RecordRequestRevisionInput,
        expected_base_version: u64,
        facts: Option<super::RequestBasePublicationFacts>,
        children: Vec<super::RequestStackChildFacts>,
    ) -> Result<RequestRevisionMutation, PostgresError> {
        let observed = self.observed_request(&input.request_id).await?;
        self.publish_request_revision(
            input,
            ObservedRevisionBase {
                repo_id: &observed.repo_id,
                base_version: expected_base_version,
            },
            facts,
            children,
            None,
            None,
        )
        .await
    }

    pub async fn record_pushed_request_revision(
        &self,
        input: RecordRequestRevisionInput,
        observed: &Request,
        facts: Option<super::RequestBasePublicationFacts>,
        children: Vec<super::RequestStackChildFacts>,
        objects: PushedRevisionObjects,
    ) -> Result<RequestRevisionMutation, PostgresError> {
        self.publish_request_revision(
            input,
            ObservedRevisionBase {
                repo_id: &observed.repo_id,
                base_version: observed.change()?.base_version,
            },
            facts,
            children,
            None,
            Some(RevisionObjects::Git(Box::new(objects))),
        )
        .await
    }

    pub async fn record_native_request_revision(
        &self,
        input: RecordRequestRevisionInput,
        observed: &Request,
        stack: (
            Option<super::RequestBasePublicationFacts>,
            Vec<super::RequestStackChildFacts>,
        ),
        upload: super::NativeRequestUpload,
    ) -> Result<RequestRevisionMutation, PostgresError> {
        let (facts, children) = stack;
        self.publish_request_revision(
            input,
            ObservedRevisionBase {
                repo_id: &observed.repo_id,
                base_version: observed.change()?.base_version,
            },
            facts,
            children,
            None,
            Some(RevisionObjects::Native(Box::new(upload))),
        )
        .await
    }

    pub async fn record_request_revision_context(
        &self,
        input: RecordRequestRevisionInput,
        context: super::RequestRevisionContextPublication,
        facts: Option<super::RequestBasePublicationFacts>,
        children: Vec<super::RequestStackChildFacts>,
    ) -> Result<RequestRevisionMutation, PostgresError> {
        let observed = self.observed_request(&input.request_id).await?;
        self.publish_request_revision(
            input,
            ObservedRevisionBase {
                repo_id: &observed.repo_id,
                base_version: context.expected_base_version,
            },
            facts,
            children,
            Some(context),
            None,
        )
        .await
    }

    async fn observed_request(&self, request_id: &str) -> Result<Request, PostgresError> {
        self.request_by_id(request_id)
            .await?
            .ok_or_else(|| PostgresError::not_found("request not found"))
    }

    async fn publish_request_revision(
        &self,
        input: RecordRequestRevisionInput,
        observed: ObservedRevisionBase<'_>,
        facts: Option<super::RequestBasePublicationFacts>,
        children: Vec<super::RequestStackChildFacts>,
        context: Option<super::RequestRevisionContextPublication>,
        pushed: Option<RevisionObjects>,
    ) -> Result<RequestRevisionMutation, PostgresError> {
        let expected_base_version = observed.base_version;
        let tx = self.db.begin().await.map_err(PostgresError::internal)?;
        lock_repository(&tx, observed.repo_id, RepositoryLock::Work).await?;
        let request = request_by_id(&tx, &input.request_id)
            .await?
            .filter(|request| request.repo_id == observed.repo_id)
            .ok_or_else(|| PostgresError::not_found("request not found"))?;
        let repo = repo_by_id(&tx, &request.repo_id, &input.actor_user_id).await?;
        if let Some(RevisionObjects::Git(pushed)) = &pushed {
            ensure_object_generation(&tx, &request.repo_id, pushed).await?;
        }
        let request =
            super::request_stack::lock_graph(&tx, &request, input.new_base.as_ref()).await?;
        if let Some(context) = &context
            && let Some(accepted) = super::request_revision_context::receipt(
                &tx,
                &repo,
                &request,
                &input.actor_user_id,
                context,
            )
            .await?
        {
            tx.commit().await.map_err(PostgresError::internal)?;
            return Ok(accepted);
        }
        if let Some(context) = &context {
            super::request_revision_context::validate(
                &tx,
                &request,
                &input,
                context,
                facts.as_ref(),
            )
            .await?;
        }
        let publication = super::request_stack::validate_publication(
            &tx,
            &request,
            &input,
            expected_base_version,
            facts.as_ref(),
            &repo,
        )
        .await?;
        ensure_user_exists(&tx, &input.actor_user_id).await?;
        let mut input = input;
        input.new_base_stack_depth = match input.new_base.as_ref() {
            Some(scope_domain::requests::RequestBase::Request { .. }) => Some(publication.depth),
            _ => None,
        };
        let now_unix = input.now_unix;
        let actor = request_actor(&tx, &repo, &request, &input.actor_user_id).await?;
        let event_id_exists = request_event_by_id(&tx, &input.event_id).await?.is_some();
        let active_auto_merge = lock_active_intent_for_request(&tx, &request.id).await?;
        let actor_user_id = input.actor_user_id.clone();
        let mut mutation = record_request_revision(request, actor, event_id_exists, input)?;
        if let Some(parent) = publication.parent.as_ref() {
            let evidence = parent.change()?.stack_status.requires_restack();
            let integration_conflict = mutation.request.change()?.stack_status
                == scope_domain::requests::RequestStackStatus::IntegrationConflict;
            let refreshed = scope_domain::requests::refresh_request_stack(
                mutation.request,
                Some(parent),
                scope_domain::requests::RequestParentGitFacts {
                    parent_contains_pin: true,
                    ancestor_blocked: evidence,
                    integration_conflict,
                },
                now_unix,
            )?;
            mutation.request = refreshed.request;
        }
        save_request_row(&tx, &mutation.request).await?;
        insert_request_event_row(&tx, &mutation.event).await?;
        insert_revision(&tx, &mutation.revision).await?;
        let compaction = match &pushed {
            Some(RevisionObjects::Git(objects)) => {
                super::git_segments::register_request_pool_pack(
                    &tx,
                    &mutation.request,
                    &objects.pool_pack,
                    now_unix,
                )
                .await?
            }
            Some(RevisionObjects::Native(upload)) => {
                super::native_vcs::record_request_revision(
                    &tx,
                    &mutation.request.repo_id,
                    &mutation.revision,
                    upload,
                )
                .await?;
                super::git_segments::RequestPackCompactionDue::none()
            }
            None => super::git_segments::RequestPackCompactionDue::none(),
        };
        super::request_checks::clear_current_evaluation(&tx, &mutation.request.id).await?;
        let mut mutation = if let Some(stored) = active_auto_merge {
            let stopped = stop_request_auto_merge(
                &mutation.request,
                &stored.intent,
                RequestAutoMergeStopReason::RequestChanged,
                automatic_event_id("stopped", &stored.intent.id),
                now_unix,
            )?;
            let mut stopped_auto_merges = mutation.stopped_auto_merges;
            persist_auto_merge_stop(&tx, stored.model, &stopped, &mut stopped_auto_merges).await?;
            RequestRevisionMutation {
                request: stopped.request,
                stopped_auto_merges,
                ..mutation
            }
        } else {
            mutation
        };
        super::request_attention::reactivate_attention_for_activity(
            &tx,
            &mutation.request.id,
            &actor_user_id,
            mutation.request.activity_version,
            mutation.revision.created_at_unix,
        )
        .await?;
        super::request_stack::refresh_children(
            &tx,
            &mutation.request,
            &children,
            now_unix,
            &mut mutation.stopped_auto_merges,
        )
        .await?;
        if let Some(context) = &context {
            super::request_revision_context::save_receipt(&tx, context, &mutation).await?;
        }
        compaction.commit(tx, now_unix).await?;
        Ok(mutation)
    }
}

enum RevisionObjects {
    Git(Box<PushedRevisionObjects>),
    Native(Box<super::NativeRequestUpload>),
}

#[derive(Clone, Debug)]
pub struct PushedRevisionObjects {
    pub object_generation: String,
    pub pool_pack: scope_domain::repository::git::GitPoolPack,
}

pub(super) async fn ensure_object_generation<C: sea_orm::ConnectionTrait>(
    tx: &C,
    repo_id: &str,
    objects: &PushedRevisionObjects,
) -> Result<(), PostgresError> {
    let config = super::entities::repository::Entity::find_by_id(repo_id)
        .select_only()
        .column(super::entities::repository::Column::RepoConfig)
        .into_tuple::<serde_json::Value>()
        .one(tx)
        .await?
        .ok_or_else(|| PostgresError::not_found("repo not found"))?;
    let config: scope_domain::repo_config::RepoConfig =
        serde_json::from_value(config).map_err(PostgresError::internal)?;
    let view = match &objects.pool_pack.owner {
        GitPoolPackOwner::Request {
            scope: RequestPackScope::View(view),
            ..
        } => view,
        GitPoolPackOwner::Request {
            scope: RequestPackScope::Full,
            ..
        }
        | GitPoolPackOwner::Main { .. } => config.views.full(),
    };
    if config.object_generation_for_view(view) == objects.object_generation {
        Ok(())
    } else {
        Err(PostgresError::conflict(
            "repository visibility changed during the push; retry",
        ))
    }
}

struct ObservedRevisionBase<'a> {
    repo_id: &'a str,
    base_version: u64,
}

#[cfg(test)]
pub(super) mod tests;
