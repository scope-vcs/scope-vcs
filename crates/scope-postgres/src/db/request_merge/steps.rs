use super::{
    ExpectedRequestAutoMerge, ExpectedRequestMergeEvidence, RejectedMerge, evidence,
    landed::record_main_advance,
};
use crate::{
    db::{
        RequestStackChildFacts, entities,
        repository_access::repository_access,
        request_auto_merge::{
            StoredIntent, lock_active_intent_for_request, persist_existing_auto_merge_mutation,
        },
        request_lifecycle_effects::persist_lifecycle_mutation,
        request_revision_rows::latest_revision_for_request,
        request_rows::request_by_id,
    },
    error::PostgresError,
};
use scope_domain::{
    repository::access::RepositoryAccessContext,
    requests::{
        ExpectedAutoMergeClaim, MainAdvanceKind, MergeAutoMerge, MergeCommitFacts, MergeDecision,
        MergeFacts, MergeGitHead, MergeOutcome, MergeReadinessFacts, MergeRefusal, MergeStep,
        Request, RequestActor, RequestAutoMergeMutation, RequestLifecycleMutation, RequestRevision,
        RequestViewMains, StoppedAutoMergeIntent, StoredAutoMergeClaim, decide_merge,
        request_checks_outcome,
    },
};
use sea_orm::{DatabaseTransaction, EntityTrait, QuerySelect};

pub(super) struct MergeClaim<'a> {
    pub(super) request_id: &'a str,
    pub(super) actor_user_id: &'a str,
    pub(super) expected_auto_merge: Option<&'a ExpectedRequestAutoMerge>,
    pub(super) expected_merge_evidence: &'a ExpectedRequestMergeEvidence,
    pub(super) checked_at_unix: u64,
}

pub(super) struct LockedMerge {
    pub(super) request: Request,
    pub(super) context: RepositoryAccessContext,
    pub(super) repo_row: entities::repository::Model,
    locked_auto_merge: Option<StoredIntent>,
    latest_revision: Option<RequestRevision>,
    actor_exists: bool,
    checks: Result<evidence::LockedMergeChecks, PostgresError>,
}

pub(super) struct MergeLanding<'a> {
    pub(super) git_head: MergeGitHead<'a>,
    pub(super) prepared_request_head_oid: &'a str,
    pub(super) prepared_repository_change_version: u64,
    pub(super) merged_main_oid: &'a str,
    pub(super) merged_event_id: String,
    pub(super) now_unix: u64,
}

pub(super) enum Refusal {
    Rejected(PostgresError),
    StopAutoMerge(PostgresError, Box<RequestAutoMergeMutation>),
}

pub(super) struct FinishedMerge {
    pub(super) request: RequestLifecycleMutation,
    pub(super) checks: evidence::LockedMergeChecks,
    pub(super) stopped_auto_merges: Vec<StoppedAutoMergeIntent>,
}

fn repo_not_found(repo_id: &str) -> PostgresError {
    PostgresError::not_found(format!("repo {repo_id} not found"))
}

impl LockedMerge {
    pub(super) async fn lock(
        tx: &DatabaseTransaction,
        repo_id: &str,
        claim: &MergeClaim<'_>,
    ) -> Result<Self, PostgresError> {
        let observed = request_by_id(tx, claim.request_id)
            .await?
            .filter(|request| request.repo_id == repo_id)
            .ok_or_else(|| PostgresError::not_found("request not found"))?;
        let request = crate::db::request_stack::lock_graph(tx, &observed, None).await?;
        if request.repo_id != repo_id {
            return Err(PostgresError::not_found("request not found"));
        }
        let locked_auto_merge = match claim.expected_auto_merge {
            Some(expected) => {
                entities::request_auto_merge_intent::Entity::find_by_id(&expected.intent_id)
                    .lock_exclusive()
                    .one(tx)
                    .await?
                    .map(StoredIntent::from_model)
                    .transpose()?
            }
            None => lock_active_intent_for_request(tx, &request.id).await?,
        };
        let latest_revision = latest_revision_for_request(tx, &request.id).await?;
        let actor_exists = entities::user::Entity::find_by_id(claim.actor_user_id)
            .one(tx)
            .await?
            .is_some();
        let repo_row = entities::repository::Entity::find_by_id(repo_id)
            .one(tx)
            .await?
            .ok_or_else(|| repo_not_found(repo_id))?;
        let context = repository_access(tx, repo_id, Some(claim.actor_user_id))
            .await?
            .ok_or_else(|| repo_not_found(repo_id))?;
        let checks = evidence::locked_merge_checks(
            tx,
            &request,
            claim.expected_merge_evidence,
            claim.checked_at_unix,
        )
        .await;
        Ok(Self {
            request,
            context,
            repo_row,
            locked_auto_merge,
            latest_revision,
            actor_exists,
            checks,
        })
    }

    pub(super) fn reads_view_main(&self) -> bool {
        self.checks.is_ok() && self.request.reads_view_main(&self.context.views)
    }

    pub(super) async fn decide(
        &mut self,
        tx: &DatabaseTransaction,
        claim: &MergeClaim<'_>,
        view_mains: &RequestViewMains,
        landing: MergeLanding<'_>,
    ) -> Result<MergeOutcome, Refusal> {
        let readiness = match &self.checks {
            Ok(checks) => Some((
                request_checks_outcome(
                    &self.request.id,
                    &self
                        .request
                        .change()
                        .map_err(|error| Refusal::Rejected(error.into()))?
                        .head_oid,
                    checks.evaluation.as_ref(),
                    &checks.results,
                ),
                crate::db::github::review_bot_statuses::reviews_outcome(
                    tx,
                    &self.request,
                    &self.context.views,
                )
                .await
                .map_err(Refusal::Rejected)?,
            )),
            Err(_) => None,
        };
        let decision = decide_merge(
            MergeFacts {
                request: &self.request,
                repository_id: &self.context.record.id,
                repository_lifecycle: self.context.record.lifecycle_state,
                actor: RequestActor {
                    access: &self.context.access,
                    is_invitee: false,
                    views: &self.context.views,
                },
                actor_user_id: claim.actor_user_id,
            },
            MergeStep::Commit(Box::new(MergeCommitFacts {
                latest_revision: self.latest_revision.as_ref(),
                auto_merge: auto_merge(claim.expected_auto_merge, &self.locked_auto_merge),
                actor_exists: self.actor_exists,
                repository_incarnation_id: &self.repo_row.incarnation_id,
                repository_change_version: self.context.record.change_version,
                git_head: landing.git_head,
                readiness: readiness.map(|(checks, reviews)| MergeReadinessFacts {
                    view_mains,
                    checks,
                    reviews,
                }),
                prepared_request_head_oid: landing.prepared_request_head_oid,
                prepared_repository_change_version: landing.prepared_repository_change_version,
                merged_main_oid: landing.merged_main_oid,
                merged_event_id: landing.merged_event_id,
                now_unix: landing.now_unix,
            })),
        );
        match decision {
            Ok(MergeDecision::Merge(outcome)) => Ok(*outcome),
            Ok(MergeDecision::Proceed) => Err(Refusal::Rejected(PostgresError::internal_message(
                "merge commit was not decided",
            ))),
            Err(MergeRefusal::Rejected(error)) => Err(Refusal::Rejected(error.into())),
            Err(MergeRefusal::RepositoryMoved) => {
                Err(Refusal::Rejected(PostgresError::repository_moved(
                    "repo changed since merge was prepared; retry merge",
                )))
            }
            Err(MergeRefusal::ReadinessUnavailable) => {
                Err(Refusal::Rejected(match &mut self.checks {
                    Err(error) => std::mem::replace(
                        error,
                        PostgresError::internal_message("merge readiness was consumed"),
                    ),
                    Ok(_) => PostgresError::internal_message("merge readiness was not loaded"),
                }))
            }
            Err(MergeRefusal::AutoMergeStopped { error, stop }) => {
                Err(Refusal::StopAutoMerge(error.into(), stop))
            }
        }
    }

    pub(super) async fn refuse(
        &mut self,
        tx: &DatabaseTransaction,
        refusal: Refusal,
    ) -> RejectedMerge {
        let (error, stop) = match refusal {
            Refusal::Rejected(error) => return error.into(),
            Refusal::StopAutoMerge(error, stop) => (error, stop),
        };
        let Some(locked) = self.locked_auto_merge.take() else {
            return PostgresError::internal_message("stopped an auto-merge that was not locked")
                .into();
        };
        if let Err(persist) = persist_existing_auto_merge_mutation(tx, locked.model, &stop).await {
            return persist.into();
        }
        match stop.stopped() {
            Some(stopped) => RejectedMerge::after_auto_merge_stop(error, stopped),
            None => PostgresError::internal_message("a stopped auto-merge has no reason").into(),
        }
    }

    pub(super) async fn finish(
        self,
        tx: &DatabaseTransaction,
        outcome: MergeOutcome,
        actor_user_id: &str,
        main_oid: &str,
        (stack_children, now_unix): (&[RequestStackChildFacts], u64),
    ) -> Result<FinishedMerge, PostgresError> {
        let checks = self.checks?;
        let repo_id = &self.context.record.id;
        persist_lifecycle_mutation(tx, &outcome.request.request, &outcome.request.events).await?;
        crate::db::request_links::close_requests_resolved_by_merge(
            tx,
            &outcome.request.request,
            &self.context.views,
            now_unix,
        )
        .await?;
        record_main_advance(
            tx,
            repo_id,
            actor_user_id,
            MainAdvanceKind::NativeMerge,
            now_unix,
        )
        .await?;
        let fulfilled = outcome.fulfill_auto_merge(main_oid, now_unix)?;
        let request = match (fulfilled, self.locked_auto_merge) {
            (Some(fulfilled), Some(locked)) => {
                persist_existing_auto_merge_mutation(tx, locked.model, &fulfilled).await?;
                RequestLifecycleMutation {
                    request: fulfilled.request,
                    events: outcome
                        .request
                        .events
                        .into_iter()
                        .chain(std::iter::once(fulfilled.event))
                        .collect(),
                }
            }
            _ => outcome.request,
        };
        let mut stopped_auto_merges = Vec::new();
        crate::db::request_stack::retarget_children(
            tx,
            &request.request,
            stack_children,
            &self.context.views,
            now_unix,
            &mut stopped_auto_merges,
        )
        .await?;
        Ok(FinishedMerge {
            request,
            checks,
            stopped_auto_merges,
        })
    }
}

fn auto_merge<'a>(
    expected: Option<&'a ExpectedRequestAutoMerge>,
    locked: &'a Option<StoredIntent>,
) -> MergeAutoMerge<'a> {
    match (expected, locked) {
        (Some(expected), stored) => MergeAutoMerge::Claimed {
            expected: ExpectedAutoMergeClaim {
                revision_id: &expected.revision_id,
                head_oid: &expected.head_oid,
                claim_token: &expected.claim_token,
                fulfilled_event_id: &expected.fulfilled_event_id,
            },
            stored: stored.as_ref().map(|stored| StoredAutoMergeClaim {
                intent: &stored.intent,
                claim_token: stored.model.claim_token.as_deref(),
                claim_expires_at_unix: stored
                    .model
                    .claim_expires_at_unix
                    .and_then(|expires| u64::try_from(expires).ok()),
            }),
        },
        (None, Some(stored)) => MergeAutoMerge::Active(&stored.intent),
        (None, None) => MergeAutoMerge::None,
    }
}
