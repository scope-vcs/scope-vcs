use super::{
    AdminStore, CatalogFixture, acquire_aggregate_lock, entities,
    repository_rows::insert_repository,
    request_discussion_rows::{insert_discussion, insert_reply, save_read_state},
    request_revision_rows::insert_revision,
    request_rows::{insert_request_event_row, insert_request_row},
};
#[cfg(any(test, feature = "test-support"))]
use super::{
    AuthStore, MetadataStore, RepositoryStore, RequestStore, repository_from_model,
    repository_rows::{save_repository_delta, save_repository_rows},
    request_rows::{request_by_id, save_request_row},
};
#[cfg(any(test, feature = "test-support"))]
use crate::db::locks::{RepositoryLock, lock_repository};
#[cfg(feature = "seeding")]
use crate::db::sql::{IntColExt, PgConnExt, RowExt};
#[cfg(any(test, feature = "test-support"))]
use scope_domain::{
    repository::Repository,
    requests::{Request, RequestEvent, StoredRequest},
};
use sea_orm::{ActiveModelTrait, ConnectionTrait, IntoActiveModel, TransactionTrait};
#[cfg(any(test, feature = "test-support"))]
use sea_orm::{ConnectOptions, Database, DatabaseConnection, EntityTrait, Statement};
#[cfg(any(test, feature = "test-support"))]
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicU64, Ordering},
};
use {crate::error::PostgresError, scope_domain::account::UserAccount};

#[cfg(test)]
pub(crate) mod request_fixtures;

#[cfg(any(test, feature = "test-support"))]
#[expect(clippy::unwrap_used)]
mod public_request;
#[cfg(any(test, feature = "test-support"))]
pub use public_request::{public_request_catalog, public_start_input, start_public_request};

#[cfg(any(test, feature = "test-support"))]
#[expect(clippy::expect_used)]
mod database_templates;

#[cfg(any(test, feature = "test-support"))]
#[expect(unsafe_code)]
mod process_os;

#[cfg(any(test, feature = "test-support"))]
mod process_server;

#[cfg(any(test, feature = "test-support"))]
mod held_removal;
#[cfg(any(test, feature = "test-support"))]
pub use held_removal::HeldRemoval;

#[cfg(any(test, feature = "test-support"))]
mod stale_cleanup;

#[cfg(any(test, feature = "test-support"))]
#[expect(clippy::expect_used)]
mod runtime;
#[cfg(any(test, feature = "test-support"))]
use runtime::{run_test_future, test_runtime};

#[cfg(any(test, feature = "test-support"))]
#[derive(Clone, Debug)]
pub struct TestDatabaseTarget {
    database_url: String,
    #[cfg(test)]
    schema_name: String,
    active_database: Arc<tokio::sync::Mutex<std::sync::Weak<TestSchemaLease>>>,
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Clone, Debug)]
pub(super) enum TestDatabaseCleanup {
    #[cfg(test)]
    Schema {
        database_url: String,
        schema_name: String,
    },
    Database {
        admin_url: String,
        database_name: String,
        outstanding: Arc<tokio::sync::SemaphorePermit<'static>>,
    },
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Debug)]
pub(super) struct TestSchemaLease {
    database: Arc<sea_orm::DatabaseConnection>,
    database_url: String,
    cleanup: TestDatabaseCleanup,
}

#[cfg(any(test, feature = "test-support"))]
impl Drop for TestSchemaLease {
    fn drop(&mut self) {
        let database = Arc::clone(&self.database);
        let cleanup = self.cleanup.clone();
        test_runtime().spawn(async move {
            match cleanup {
                TestDatabaseCleanup::Database {
                    admin_url,
                    database_name,
                    outstanding,
                } => {
                    test_runtime().spawn(async move { database.close_by_ref().await });
                    database_templates::drop_database(&admin_url, &database_name).await;
                    drop(outstanding);
                }
                #[cfg(test)]
                TestDatabaseCleanup::Schema {
                    database_url,
                    schema_name,
                } => {
                    if let Err(error) = database.close_by_ref().await {
                        eprintln!(
                            "closing test schema connection failed for {schema_name}: {error}"
                        );
                    }
                    let dropped = async {
                        let db = Database::connect(database_url).await?;
                        let dropped = db
                            .execute_unprepared(&format!(
                                "DROP SCHEMA IF EXISTS {} CASCADE",
                                quote_pg_ident(&schema_name)
                            ))
                            .await;
                        db.close().await?;
                        dropped.map(|_| ())
                    }
                    .await;
                    if let Err(error) = dropped {
                        eprintln!("test schema cleanup failed for {schema_name}: {error}");
                    }
                }
            }
        });
    }
}

#[cfg(any(test, feature = "test-support"))]
impl TestDatabaseTarget {
    pub fn required() -> anyhow::Result<Self> {
        let database_url = process_server::database_url()?;
        Ok(Self {
            database_url,
            #[cfg(test)]
            schema_name: unique_test_schema_name(),
            active_database: Arc::default(),
        })
    }

    #[cfg(test)]
    pub(super) fn schema_database_url(&self) -> String {
        let separator = if self.database_url.contains('?') {
            '&'
        } else {
            '?'
        };
        format!(
            "{}{separator}options[search_path]={}",
            self.database_url, self.schema_name
        )
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(super) fn connect_postgres_test_store(
    target: &TestDatabaseTarget,
) -> anyhow::Result<MetadataStore> {
    let target = target.clone();
    run_test_future(async move { database_templates::connect_store(&target).await })
}

#[cfg(test)]
pub(super) async fn connect_isolated_test_database(
    target: &TestDatabaseTarget,
) -> anyhow::Result<(Arc<DatabaseConnection>, Arc<TestSchemaLease>)> {
    let admin = Database::connect(&target.database_url).await?;
    admin
        .execute_raw(Statement::from_string(
            admin.get_database_backend(),
            format!(
                "CREATE SCHEMA IF NOT EXISTS {}",
                quote_pg_ident(&target.schema_name)
            ),
        ))
        .await?;

    let mut options = ConnectOptions::new(target.database_url.clone());
    options
        .max_connections(8)
        .min_connections(1)
        .set_schema_search_path(target.schema_name.clone());
    let db = Arc::new(Database::connect(options).await?);
    let test_schema = Arc::new(TestSchemaLease {
        database: Arc::clone(&db),
        database_url: target.database_url.clone(),
        cleanup: TestDatabaseCleanup::Schema {
            database_url: target.database_url.clone(),
            schema_name: target.schema_name.clone(),
        },
    });
    Ok((db, test_schema))
}

impl AdminStore {
    #[cfg(feature = "seeding")]
    pub async fn dev_seed_profile(&self) -> Result<Option<bool>, PostgresError> {
        self.db
            .pg_run(
                "CREATE TABLE IF NOT EXISTS dev_seed_profile (
                    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
                    showcase boolean NOT NULL
                )",
                [],
            )
            .await?;
        self.db
            .pg_scalar("SELECT showcase FROM dev_seed_profile", [])
            .await
    }

    #[cfg(feature = "seeding")]
    pub async fn record_dev_seed_profile(&self, showcase: bool) -> Result<(), PostgresError> {
        self.db
            .pg_run(
                "INSERT INTO dev_seed_profile (showcase) VALUES ($1)",
                [showcase.into()],
            )
            .await
    }

    #[cfg(feature = "seeding")]
    pub async fn next_seed_upload_operation(
        &self,
        request_id: &str,
        uploader_id: &str,
        operation_id: &str,
        now_unix: u64,
    ) -> Result<String, PostgresError> {
        self.db
            .pg_scalar(
                "WITH expired AS (
                    SELECT operation_id FROM scope_request_media_attachments
                    WHERE request_id = $1 AND uploader_user_id = $2
                      AND starts_with(operation_id, $3)
                      AND state = 'Prepared' AND upload_expires_at_unix <= $4
                 )
                 SELECT $3 || attempt
                 FROM generate_series(1, (SELECT count(*) + 1 FROM expired)) AS attempt
                 WHERE NOT EXISTS (SELECT 1 FROM expired WHERE operation_id = $3 || attempt)
                 ORDER BY attempt LIMIT 1",
                [
                    request_id.into(),
                    uploader_id.into(),
                    format!("{operation_id}_").into(),
                    now_unix.to_i64("seed upload time")?.into(),
                ],
            )
            .await?
            .ok_or_else(|| PostgresError::internal_message("No available seed upload operation"))
    }

    #[cfg(feature = "seeding")]
    pub async fn replace_catalog_for_seed(
        &self,
        catalog: CatalogFixture,
    ) -> Result<(), PostgresError> {
        replace_catalog(self.db.as_ref(), catalog).await
    }

    #[cfg(feature = "seeding")]
    pub async fn insert_catalog_for_seed(
        &self,
        catalog: CatalogFixture,
    ) -> Result<(), PostgresError> {
        seed_catalog(self.db.as_ref(), catalog).await
    }

    #[cfg(feature = "seeding")]
    pub async fn extend_catalog_for_seed(
        &self,
        catalog: CatalogFixture,
    ) -> Result<(), PostgresError> {
        let tx = self.db.begin().await?;
        seed_catalog_rows(&tx, catalog, false).await?;
        Ok(tx.commit().await?)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn execute_for_tests(&self, sql: &str) -> Result<(), PostgresError> {
        self.db.execute_unprepared(sql).await?;
        Ok(())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn seed_catalog_for_tests(&self, catalog: CatalogFixture) -> Result<(), PostgresError> {
        let db = Arc::clone(&self.db);
        run_test_future(async move { seed_catalog(db.as_ref(), catalog).await })
    }
}

const CATALOG_SEED_NOW_UNIX: u64 = 1_700_000_000;

#[cfg(any(test, feature = "test-support"))]
impl AuthStore {
    pub async fn insert_user_for_tests(&self, user: UserAccount) -> Result<(), PostgresError> {
        entities::user::Model::from_domain(&user)
            .into_active_model()
            .insert(self.db.as_ref())
            .await?;
        Ok(())
    }

    pub async fn user_for_tests(
        &self,
        user_id: &str,
    ) -> Result<Option<UserAccount>, PostgresError> {
        Ok(entities::user::Entity::find_by_id(user_id.to_string())
            .one(self.db.as_ref())
            .await?
            .map(entities::user::Model::into_domain))
    }
}

#[cfg(any(test, feature = "test-support"))]
impl RepositoryStore {
    pub async fn replace_repository_for_tests(
        &self,
        repo: Repository,
    ) -> Result<(), PostgresError> {
        let tx = self.db.begin().await?;
        ensure_repository_users_for_tests(&tx, &repo).await?;
        lock_repository(&tx, &repo.record.id, RepositoryLock::Lifecycle).await?;
        match entities::repository::Entity::find_by_id(repo.record.id.clone())
            .one(&tx)
            .await?
        {
            Some(row) => {
                let before = repository_from_model(&tx, row).await?;
                save_repository_rows(&tx, &before, &repo).await?;
                super::dependency_analysis::enqueue_dependency_analysis_for_repository(
                    &tx,
                    &repo,
                    CATALOG_SEED_NOW_UNIX,
                )
                .await?;
            }
            None => insert_repository(&tx, &repo).await?,
        }
        Ok(tx.commit().await?)
    }

    pub async fn recreate_repository_for_tests(
        &self,
        repo: Repository,
    ) -> Result<(), PostgresError> {
        let tx = self.db.begin().await?;
        ensure_repository_users_for_tests(&tx, &repo).await?;
        lock_repository(&tx, &repo.record.id, RepositoryLock::Lifecycle).await?;
        entities::repository::Entity::delete_by_id(repo.record.id.clone())
            .exec(&tx)
            .await?;
        insert_repository(&tx, &repo).await?;
        Ok(tx.commit().await?)
    }

    pub async fn mutate_repository_for_tests(
        &self,
        repo_id: &str,
        op: impl FnOnce(&mut scope_domain::repository::Repository),
    ) -> Result<(), PostgresError> {
        let tx = self.db.begin().await?;
        lock_repository(&tx, repo_id, RepositoryLock::Lifecycle).await?;
        let row = entities::repository::Entity::find_by_id(repo_id)
            .one(&tx)
            .await?
            .ok_or_else(|| PostgresError::not_found("test repository not found"))?;
        let mut repo = repository_from_model(&tx, row).await?;
        let before = repo.clone();
        op(&mut repo);
        save_repository_delta(&tx, &before, &repo, CATALOG_SEED_NOW_UNIX).await?;
        Ok(tx.commit().await?)
    }

    pub async fn repository_count_for_tests(&self) -> Result<u64, PostgresError> {
        use sea_orm::PaginatorTrait;
        entities::repository::Entity::find()
            .count(self.db.as_ref())
            .await
            .map_err(PostgresError::from)
    }
}

#[cfg(any(test, feature = "test-support"))]
impl RequestStore {
    pub async fn mutate_request_for_tests(
        &self,
        request_id: &str,
        op: impl FnOnce(&mut StoredRequest),
    ) -> Result<(), PostgresError> {
        let mut request = request_by_id(self.db.as_ref(), request_id)
            .await?
            .ok_or_else(|| PostgresError::not_found("test request not found"))?
            .stored();
        op(&mut request);
        save_request_row(self.db.as_ref(), &Request::restore(request)?).await
    }

    #[expect(clippy::expect_used)]
    pub async fn set_request_head_for_tests(
        &self,
        request_id: &str,
        head_oid: &str,
        pushed_at_unix: u64,
    ) -> Result<(), PostgresError> {
        self.mutate_request_for_tests(request_id, |request| {
            let change = request.change.as_mut().expect("test request has no change");
            change.head_oid = head_oid.to_string();
            change.pushed_at_unix = Some(pushed_at_unix);
            request.updated_at_unix = pushed_at_unix;
        })
        .await
    }

    pub async fn request_for_tests(
        &self,
        request_id: &str,
    ) -> Result<Option<Request>, PostgresError> {
        request_by_id(self.db.as_ref(), request_id).await
    }

    pub async fn request_events_for_tests(&self) -> Result<Vec<RequestEvent>, PostgresError> {
        entities::request_event::Entity::find()
            .all(self.db.as_ref())
            .await?
            .into_iter()
            .map(entities::request_event::Model::try_into_domain)
            .collect()
    }
}

#[cfg(any(test, feature = "test-support"))]
async fn ensure_repository_users_for_tests<C: sea_orm::ConnectionTrait>(
    conn: &C,
    repo: &Repository,
) -> Result<(), PostgresError> {
    for user in repository_users(repo) {
        if entities::user::Entity::find_by_id(user.id.clone())
            .one(conn)
            .await?
            .is_none()
        {
            entities::user::Model::from_domain(&user)
                .into_active_model()
                .insert(conn)
                .await?;
        }
    }
    Ok(())
}

pub(crate) fn test_user(id: &str, handle: &str) -> UserAccount {
    UserAccount {
        id: id.to_string(),
        handle: handle.to_string(),
        email: format!("{id}@scope.test"),
        email_verified: true,
    }
}

#[cfg(any(test, feature = "test-support"))]
#[expect(clippy::unwrap_used)]
pub(crate) fn ready_repository(
    owner: &UserAccount,
    name: &str,
    incarnation_id: &str,
) -> scope_domain::repository::Repository {
    let zone = scope_domain::views::ZoneId::parse("public").unwrap();
    let mut repo =
        scope_domain::repository::Repository::new(owner, name, zone, incarnation_id).unwrap();
    repo.record.lifecycle_state = scope_domain::repository::RepoLifecycleState::Ready;
    repo
}

fn repository_users(
    repo: &scope_domain::repository::Repository,
) -> impl Iterator<Item = UserAccount> + '_ {
    let owner = (&repo.record.owner_user_id, &repo.record.owner_handle);
    std::iter::once(owner)
        .chain(
            repo.collaboration
                .members
                .iter()
                .map(|member| (&member.user_id, &member.user_id)),
        )
        .map(|(id, handle)| test_user(id, handle))
}

#[cfg(feature = "seeding")]
async fn replace_catalog(
    db: &sea_orm::DatabaseConnection,
    catalog: CatalogFixture,
) -> Result<(), PostgresError> {
    let tx = db.begin().await?;
    let catalog_tables = tx
        .pg_one(
            "
                SELECT (SELECT showcase FROM dev_seed_profile) AS showcase,
                       string_agg(format('%I.%I', schemaname, tablename), ', ' ORDER BY tablename) AS tables,
                       string_agg(format('EXISTS (SELECT 1 FROM %I.%I)', schemaname, tablename), ' OR ') AS populated
                FROM pg_tables
                WHERE schemaname = current_schema()
                  AND left(tablename, 6) = 'scope_'
            "
            .to_string(),
            [],
        )
        .await?
        .ok_or_else(|| PostgresError::internal_message("PostgreSQL did not list catalog tables"))?;
    match catalog_tables.col::<Option<bool>>("showcase")? {
        Some(false) => {
            let tables = catalog_tables.col::<String>("tables")?;
            tx.execute_unprepared(&format!("TRUNCATE TABLE {tables} RESTART IDENTITY CASCADE"))
                .await?;
        }
        Some(true) => return Err(PostgresError::conflict("Cannot replace a local showcase.")),
        None => {
            let populated = catalog_tables.col::<String>("populated")?;
            let has_data = tx
                .pg_scalar::<bool>(format!("SELECT {populated}"), [])
                .await?;
            if has_data != Some(false) {
                return Err(PostgresError::conflict(
                    "Unrecognized local seed data. Use a fresh database or ./dev/scope-dev up --isolated.",
                ));
            }
            tx.pg_run("INSERT INTO dev_seed_profile (showcase) VALUES (false)", [])
                .await?;
        }
    }
    seed_catalog_rows(&tx, catalog, true).await?;
    Ok(tx.commit().await?)
}

async fn seed_catalog(
    conn: &sea_orm::DatabaseConnection,
    catalog: CatalogFixture,
) -> Result<(), PostgresError> {
    let tx = conn.begin().await?;
    seed_catalog_rows(&tx, catalog, true).await?;
    Ok(tx.commit().await?)
}

async fn seed_catalog_rows(
    tx: &sea_orm::DatabaseTransaction,
    mut catalog: CatalogFixture,
    new_repositories: bool,
) -> Result<(), PostgresError> {
    if new_repositories {
        complete_test_users(&mut catalog);
    }
    acquire_aggregate_lock(tx, "test", "catalog").await?;
    for user in catalog.users.values() {
        entities::user::Model::from_domain(user)
            .into_active_model()
            .insert(tx)
            .await?;
    }
    for repo in catalog.repositories.values().filter(|_| new_repositories) {
        insert_repository(tx, repo).await?;
    }
    super::request_discussion_actors::save_github_accounts(
        tx,
        &catalog.github_accounts,
        CATALOG_SEED_NOW_UNIX,
    )
    .await?;
    let (naming, named): (Vec<_>, Vec<_>) = catalog
        .requests
        .values()
        .partition(|request| request.close_named_request_id().is_some());
    for request in named.into_iter().chain(naming) {
        let views = catalog
            .repositories
            .get(&request.repo_id)
            .map(|repo| repo.repo_config.views().clone())
            .ok_or_else(|| PostgresError::internal_message("seeded request has no repository"))?;
        insert_request_row(tx, request, &views).await?;
    }
    super::request_links::save_links(
        tx,
        &scope_domain::requests::RequestLinksMutation {
            added: catalog.request_links,
            removed: Vec::new(),
        },
    )
    .await?;
    for revision in catalog.request_revisions.values() {
        insert_revision(tx, revision).await?;
    }
    for (revision_id, upload) in &catalog.native_request_uploads {
        let revision = catalog.request_revisions.get(revision_id);
        let request = revision.and_then(|revision| catalog.requests.get(&revision.request_id));
        let (Some(revision), Some(request)) = (revision, request) else {
            return Err(PostgresError::internal_message(
                "seeded native upload has no request revision",
            ));
        };
        super::native_vcs::record_request_revision(tx, &request.repo_id, revision, upload).await?;
    }
    for discussion in catalog.request_discussions.values() {
        insert_discussion(tx, discussion).await?;
    }
    for reply in catalog.request_discussion_replies.values() {
        insert_reply(tx, reply).await?;
    }
    for read_state in catalog.request_discussion_read_states.values() {
        save_read_state(tx, read_state).await?;
    }
    for event in catalog.request_events.values() {
        insert_request_event_row(tx, event).await?;
    }
    Ok(())
}

fn complete_test_users(catalog: &mut CatalogFixture) {
    let users = catalog
        .repositories
        .values()
        .flat_map(repository_users)
        .collect::<Vec<_>>();
    for user in users {
        catalog.users.entry(user.id.clone()).or_insert(user);
    }
}

#[cfg(test)]
fn unique_test_schema_name() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock should be after UNIX epoch")
        .as_nanos();
    let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("scope_test_{}_{}_{}", std::process::id(), nanos, sequence)
}

#[cfg(any(test, feature = "test-support"))]
fn quote_pg_ident(identifier: &str) -> String {
    assert!(
        identifier
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'),
        "generated test schema identifiers only use postgres-safe characters"
    );
    format!("\"{}\"", identifier.replace('"', "\"\""))
}

#[cfg(feature = "test-support")]
impl MetadataStore {
    pub fn leased_test_database_url(&self) -> Option<&str> {
        self._test_schema
            .as_ref()
            .map(|lease| lease.database_url.as_str())
    }
}
