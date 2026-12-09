use crate::db::{CatalogFixture, MetadataStore, TestDatabaseTarget};
use scope_domain::{
    account::UserAccount,
    repository::{RepoLifecycleState, Repository},
    views::ZoneId,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction, Statement};
use std::time::Duration;

pub(crate) fn user(id: &str, handle: &str) -> UserAccount {
    UserAccount {
        id: id.into(),
        handle: handle.into(),
        email: format!("{handle}@example.com"),
        email_verified: true,
    }
}

pub(crate) fn repository(owner: &UserAccount, name: &str, visibility: ZoneId) -> Repository {
    let mut repository = Repository::new(
        owner,
        name,
        visibility,
        format!("repoi_{}_{name}", owner.id),
    )
    .unwrap();
    repository.record.lifecycle_state = RepoLifecycleState::Ready;
    repository
}

pub(crate) fn store_with_repositories(
    repositories: impl IntoIterator<Item = Repository>,
) -> MetadataStore {
    seeded_store(CatalogFixture {
        repositories: repositories
            .into_iter()
            .map(|repo| (repo.record.id.clone(), repo))
            .collect(),
        ..Default::default()
    })
}

pub(crate) fn seeded_store(catalog: CatalogFixture) -> MetadataStore {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    store.admin().seed_catalog_for_tests(catalog).unwrap();
    store
}

pub(crate) async fn blocked_by(held: &DatabaseTransaction) {
    let waiting_on_holder = Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE NOT granted \
         AND pg_backend_pid() = ANY(pg_blocking_pids(pid))) AS blocked",
    );
    while !held
        .query_one_raw(waiting_on_holder.clone())
        .await
        .unwrap()
        .unwrap()
        .try_get::<bool>("", "blocked")
        .unwrap()
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
