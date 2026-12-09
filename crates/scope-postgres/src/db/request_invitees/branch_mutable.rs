use super::{RequestStore, entities};
use crate::error::PostgresError;
use scope_domain::requests::{REQUEST_BRANCH_MUTABLE_STATES, RequestState};
use sea_orm::{
    ColumnTrait, Condition, EntityTrait, FromQueryResult, QueryFilter, QueryOrder, QuerySelect,
    sea_query::Expr,
};

#[derive(FromQueryResult)]
struct BranchMutableRequestRow {
    #[sea_orm(nested)]
    request: entities::request::Model,
    is_invitee: bool,
}

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "branch_mutable_requests_with_invitee_status"))]
    pub async fn branch_mutable_requests_with_invitee_status(
        &self,
        repository_id: &str,
        actor_user_id: &str,
    ) -> Result<Vec<(scope_domain::requests::Request, bool)>, PostgresError> {
        let lifecycle = REQUEST_BRANCH_MUTABLE_STATES
            .into_iter()
            .fold(Condition::any(), |condition, state| {
                condition.add(request_state_condition(state))
            });
        entities::request::Entity::find()
            .filter(entities::request::Column::RepoId.eq(repository_id))
            .filter(lifecycle)
            .column_as(
                Expr::cust_with_values(
                    "EXISTS (SELECT 1 FROM scope_request_invitees i
                     WHERE i.request_id = scope_requests.id AND i.user_id = $1)",
                    [actor_user_id],
                ),
                "is_invitee",
            )
            .order_by_asc(entities::request::Column::Id)
            .into_model::<BranchMutableRequestRow>()
            .all(self.db.as_ref())
            .await?
            .into_iter()
            .map(|row| Ok((row.request.try_into_domain()?, row.is_invitee)))
            .collect()
    }
}

fn request_state_condition(state: RequestState) -> Condition {
    use entities::request::Column;
    match state {
        RequestState::Asked | RequestState::Draft => Condition::all()
            .add(Column::MergedAtUnix.is_null())
            .add(Column::ClosedAtUnix.is_null())
            .add(Column::SubmittedAtUnix.is_null())
            .add(if state == RequestState::Asked {
                Column::AskNumber.is_not_null()
            } else {
                Column::AskNumber.is_null()
            }),
        RequestState::Open => Condition::all()
            .add(Column::MergedAtUnix.is_null())
            .add(Column::ClosedAtUnix.is_null())
            .add(Column::SubmittedAtUnix.is_not_null()),
        RequestState::Closed => Condition::all()
            .add(Column::MergedAtUnix.is_null())
            .add(Column::ClosedAtUnix.is_not_null()),
        RequestState::Merged => Condition::all().add(Column::MergedAtUnix.is_not_null()),
    }
}
