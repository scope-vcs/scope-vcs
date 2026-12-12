use super::{
    collaboration_rows::{insert_repository_collaboration, load_repository_collaboration},
    entities,
};
use sea_orm::{ActiveModelTrait, ConnectionTrait, IntoActiveModel};
use {crate::error::PostgresError, scope_domain::repository::Repository};

#[cfg(any(test, feature = "test-support"))]
mod saves;
#[cfg(any(test, feature = "test-support"))]
pub(super) use saves::{save_repository_delta, save_repository_rows};

pub(super) async fn insert_repository<C: ConnectionTrait>(
    conn: &C,
    repo: &Repository,
) -> Result<(), PostgresError> {
    entities::repository::Model::from_domain(repo)?
        .into_active_model()
        .insert(conn)
        .await?;
    insert_repository_collaboration(conn, &repo.collaboration).await
}

pub(crate) async fn repository_from_model<C: ConnectionTrait>(
    conn: &C,
    repository: entities::repository::Model,
) -> Result<Repository, PostgresError> {
    let collaboration = load_repository_collaboration(conn, &repository.id).await?;
    repository.try_into_domain(collaboration)
}
