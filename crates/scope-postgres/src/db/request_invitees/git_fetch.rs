use super::{RequestStore, entities};
use crate::error::PostgresError;
use scope_domain::requests::{GitFetchCandidates, Request};
use sea_orm::{
    ColumnTrait, Condition, EntityTrait, FromQueryResult, QueryFilter, QueryOrder, QuerySelect,
    sea_query::{Expr, SimpleExpr},
};

#[derive(FromQueryResult)]
struct GitFetchRequestRow {
    #[sea_orm(nested)]
    request: entities::request::Model,
    is_invitee: bool,
}

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "git_fetch_requests"))]
    pub async fn git_fetch_requests(
        &self,
        repository_id: &str,
        viewer_user_id: Option<&str>,
        candidates: &GitFetchCandidates,
        advertised_request_ids: &[String],
    ) -> Result<Vec<(Request, bool)>, PostgresError> {
        use entities::request::Column;
        let invitee = match viewer_user_id {
            Some(user) => Expr::cust_with_values(
                "EXISTS (SELECT 1 FROM scope_request_invitees i
                 WHERE i.request_id = scope_requests.id AND i.user_id = $1)",
                [user],
            ),
            None => Expr::val(false),
        };
        let own = match viewer_user_id {
            Some(user) => Condition::any()
                .add(Column::AuthorUserId.eq(user))
                .add(invitee.clone()),
            None => Condition::all().add(Expr::val(false)),
        };
        let selected = match candidates {
            GitFetchCandidates::Every => Condition::all(),
            GitFetchCandidates::Listing {
                own_name_prefixes,
                names,
            } => Condition::any()
                .add(Column::Name.is_in(names.iter().cloned()))
                .add(match own_name_prefixes {
                    None => own,
                    Some(prefixes) => Condition::all().add(own).add(name_has_any_prefix(prefixes)),
                }),
            GitFetchCandidates::Heads(heads) => {
                Condition::any().add(Column::HeadOid.is_in(heads.iter().cloned()))
            }
        };
        entities::request::Entity::find()
            .filter(Column::RepoId.eq(repository_id))
            .filter(Column::MergedAtUnix.is_null())
            .filter(Column::ClosedAtUnix.is_null())
            .filter(
                Condition::any()
                    .add(selected)
                    .add(Column::Id.is_in(advertised_request_ids.iter().cloned())),
            )
            .column_as(invitee, "is_invitee")
            .order_by_asc(Column::Name)
            .into_model::<GitFetchRequestRow>()
            .all(self.db.as_ref())
            .await?
            .into_iter()
            .map(|row| Ok((row.request.try_into_domain()?, row.is_invitee)))
            .collect()
    }
}

fn name_has_any_prefix(prefixes: &std::collections::BTreeSet<String>) -> SimpleExpr {
    Expr::cust_with_values(
        "EXISTS (SELECT 1 FROM unnest($1::text[]) prefix
         WHERE starts_with(scope_requests.name, prefix))",
        [prefixes.iter().cloned().collect::<Vec<_>>()],
    )
}
