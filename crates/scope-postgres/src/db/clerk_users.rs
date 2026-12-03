use super::{
    AuthInvalidation, AuthStore, acquire_aggregate_lock,
    auth_invalidations::notify_auth_invalidation,
    clerk_user_deletions::clerk_user_deletion_recorded,
    entities,
    joined_rows::{joined, prefixed_columns},
};
use crate::error::PostgresError;
use scope_domain::{
    account::UserAccount,
    account::{
        ExternalIdentity,
        deletion::CLERK_PROVIDER,
        handles::{is_reserved_handle, normalize_email, normalize_handle},
    },
};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, DatabaseBackend, EntityTrait, FromQueryResult,
    IntoActiveModel, QueryFilter, Statement, TransactionTrait,
};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClerkUserResolution {
    pub user: UserAccount,
    pub created: bool,
}

impl AuthStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "resolve_existing_clerk_user"))]
    pub async fn resolve_existing_clerk_user(
        &self,
        identity: &ExternalIdentity,
    ) -> Result<Option<UserAccount>, PostgresError> {
        let verified_email = verified_identity_email(identity)?;
        existing_identity_user(self.db.as_ref(), identity, &verified_email).await
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "clerk_subject_user"))]
    pub async fn clerk_subject_user(
        &self,
        subject: &str,
    ) -> Result<Option<UserAccount>, PostgresError> {
        let Some(identity) = entities::auth_identity::Entity::find_by_id((
            CLERK_PROVIDER.to_string(),
            subject.to_string(),
        ))
        .one(self.db.as_ref())
        .await?
        else {
            return Ok(None);
        };
        Ok(
            super::auth::load_users_by_ids(self.db.as_ref(), [identity.user_id])
                .await?
                .into_values()
                .next(),
        )
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "resolve_clerk_user"))]
    pub async fn resolve_clerk_user(
        &self,
        identity: &ExternalIdentity,
    ) -> Result<ClerkUserResolution, PostgresError> {
        let verified_email = verified_identity_email(identity)?;
        let tx = self.db.begin().await?;
        let identity_key = format!("{}:{}", identity.provider, identity.subject);
        acquire_aggregate_lock(&tx, "auth-identity", &identity_key).await?;
        acquire_aggregate_lock(&tx, "auth-email", &verified_email).await?;
        let resolution = resolve_clerk_user_in_tx(&tx, identity, &verified_email).await?;
        notify_auth_invalidation(
            &tx,
            &AuthInvalidation::User {
                user_id: resolution.user.id.clone(),
                emails: vec![resolution.user.email.clone()],
            },
        )
        .await?;
        tx.commit().await?;
        Ok(resolution)
    }
}

async fn existing_identity_user<C>(
    conn: &C,
    identity: &ExternalIdentity,
    verified_email: &str,
) -> Result<Option<UserAccount>, PostgresError>
where
    C: sea_orm::ConnectionTrait,
{
    let Some(row) = conn
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            format!(
                "SELECT {}, email_owner.id AS email_owner_id
             FROM scope_auth_identities identity
             LEFT JOIN scope_users account ON account.id = identity.user_id
             LEFT JOIN scope_users email_owner ON email_owner.email = $3
             WHERE identity.provider = $1 AND identity.subject = $2",
                prefixed_columns::<entities::user::Column>("account", "u_"),
            ),
            [
                identity.provider.as_str().into(),
                identity.subject.as_str().into(),
                verified_email.into(),
            ],
        ))
        .await?
    else {
        return Ok(None);
    };
    if !joined(&row, "u_id")? {
        return Err(PostgresError::internal_message(
            "signed-in user was not persisted",
        ));
    }
    let mut user = entities::user::Model::from_query_result(&row, "u_")?.into_domain();
    if let Some(email_owner_id) = row.try_get::<Option<String>>("", "email_owner_id")?
        && email_owner_id != user.id
    {
        return Err(PostgresError::conflict(
            "verified email belongs to another Scope user",
        ));
    }

    update_user_snapshot(&mut user, identity);
    Ok(Some(user))
}

async fn resolve_clerk_user_in_tx(
    conn: &sea_orm::DatabaseTransaction,
    identity: &ExternalIdentity,
    verified_email: &str,
) -> Result<ClerkUserResolution, PostgresError> {
    if identity.provider == CLERK_PROVIDER
        && clerk_user_deletion_recorded(conn, &identity.subject).await?
    {
        return Err(PostgresError::unauthenticated(
            "this Scope account was deleted",
        ));
    }
    if let Some(user) = existing_identity_user(conn, identity, verified_email).await? {
        update_user(conn, &user).await?;
        return Ok(ClerkUserResolution {
            user,
            created: false,
        });
    }

    let user_id = scope_user_id_for_auth_identity(identity.provider.as_str(), &identity.subject);
    let existing_user = match load_user_by_email(conn, verified_email).await? {
        Some(user) => Some(user),
        None => entities::user::Entity::find_by_id(user_id.clone())
            .one(conn)
            .await?
            .map(entities::user::Model::into_domain),
    };
    let is_existing = existing_user.is_some();
    let mut user = match existing_user {
        Some(user) => user,
        None => {
            let preferred = preferred_user_handle(identity);
            acquire_aggregate_lock(conn, "auth-handle-allocation", "global").await?;
            UserAccount {
                id: user_id.clone(),
                handle: unique_user_handle(conn, &preferred, &user_id).await?,
                email: String::new(),
                email_verified: false,
            }
        }
    };
    update_user_snapshot(&mut user, identity);

    if is_existing {
        update_user(conn, &user).await?;
    } else {
        entities::user::Model::from_domain(&user)
            .into_active_model()
            .insert(conn)
            .await?;
    }
    entities::auth_identity::Model {
        provider: identity.provider.as_str().to_string(),
        subject: identity.subject.clone(),
        user_id: user.id.clone(),
    }
    .into_active_model()
    .insert(conn)
    .await?;

    Ok(ClerkUserResolution {
        user,
        created: !is_existing,
    })
}

async fn update_user<C>(conn: &C, user: &UserAccount) -> Result<(), PostgresError>
where
    C: sea_orm::ConnectionTrait,
{
    let mut active = entities::user::Model::from_domain(user).into_active_model();
    active.handle = Set(user.handle.clone());
    active.email = Set(user.email.clone());
    active.email_verified = Set(user.email_verified);
    active.update(conn).await?;
    Ok(())
}

async fn load_user_by_email<C>(conn: &C, email: &str) -> Result<Option<UserAccount>, PostgresError>
where
    C: sea_orm::ConnectionTrait,
{
    Ok(entities::user::Entity::find()
        .filter(entities::user::Column::Email.eq(email.to_string()))
        .one(conn)
        .await?
        .map(entities::user::Model::into_domain))
}

fn update_user_snapshot(user: &mut UserAccount, identity: &ExternalIdentity) {
    user.email = identity
        .email
        .as_deref()
        .map(normalize_email)
        .unwrap_or_default();
    user.email_verified = identity.email_verified;
}

fn verified_identity_email(identity: &ExternalIdentity) -> Result<String, PostgresError> {
    if !identity.email_verified {
        return Err(PostgresError::unauthenticated("verified email required"));
    }
    let email = identity
        .email
        .as_deref()
        .map(normalize_email)
        .unwrap_or_default();
    if email.is_empty() {
        return Err(PostgresError::unauthenticated("verified email required"));
    }
    Ok(email)
}

pub fn scope_user_id_for_auth_identity(provider: &str, subject: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(provider.as_bytes());
    hasher.update(b"\0");
    hasher.update(subject.as_bytes());
    let digest = hex::encode(hasher.finalize());
    format!("scope_usr_{}", &digest[..24])
}

fn preferred_user_handle(identity: &ExternalIdentity) -> String {
    let fallback = handle_suffix(&identity.subject);
    let raw = identity
        .email
        .as_deref()
        .filter(|_| identity.email_verified)
        .and_then(|email| email.split('@').next())
        .filter(|local| !local.trim().is_empty())
        .unwrap_or(&fallback);

    normalize_handle(raw).unwrap_or(fallback)
}

fn handle_suffix(user_id: &str) -> String {
    let suffix = user_id
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .take(8)
        .collect::<String>();
    if suffix.is_empty() {
        "user".to_string()
    } else {
        format!("user-{suffix}")
    }
}

async fn unique_user_handle<C>(
    conn: &C,
    preferred: &str,
    user_id: &str,
) -> Result<String, PostgresError>
where
    C: sea_orm::ConnectionTrait,
{
    let base = normalize_handle(preferred).unwrap_or_else(|| "user".to_string());
    if handle_is_available(conn, &base, user_id).await? {
        return Ok(base);
    }

    for suffix in 2.. {
        let candidate = format!("{base}-{suffix}");
        if handle_is_available(conn, &candidate, user_id).await? {
            return Ok(candidate);
        }
    }

    unreachable!("infinite suffix search must find an available handle")
}

async fn handle_is_available<C>(
    conn: &C,
    handle: &str,
    user_id: &str,
) -> Result<bool, PostgresError>
where
    C: sea_orm::ConnectionTrait,
{
    if is_reserved_handle(handle) {
        return Ok(false);
    }

    let owner = entities::user::Entity::find()
        .filter(entities::user::Column::Handle.eq(handle.to_string()))
        .one(conn)
        .await?;
    Ok(owner.is_none_or(|user| user.id == user_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{MetadataStore, TestDatabaseTarget};
    use sea_orm::{DatabaseBackend, MockDatabase};
    use std::{collections::HashSet, sync::Arc};
    use tokio::{sync::Barrier, task::JoinSet};

    async fn resolve_concurrently(
        store: MetadataStore,
        identities: Vec<ExternalIdentity>,
    ) -> Vec<ClerkUserResolution> {
        let barrier = Arc::new(Barrier::new(identities.len()));
        let mut tasks = JoinSet::new();
        for identity in identities {
            let store = store.clone();
            let barrier = Arc::clone(&barrier);
            tasks.spawn(async move {
                barrier.wait().await;
                store.auth().resolve_clerk_user(&identity).await
            });
        }

        let mut resolutions = Vec::new();
        while let Some(result) = tasks.join_next().await {
            resolutions.push(result.unwrap().unwrap());
        }
        resolutions
    }

    #[tokio::test]
    async fn existing_identity_reads_preserve_email_resolution_and_errors() {
        use crate::db::test_support::read_budget::assert_round_trips;
        use crate::error::PostgresErrorKind;
        let store =
            MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap())
                .unwrap();
        let auth = store.auth();
        let mut identity = ExternalIdentity {
            provider: "clerk".into(),
            subject: "existing".into(),
            email: Some("Existing@Example.com".into()),
            email_verified: true,
        };
        assert!(
            assert_round_trips(1, auth.resolve_existing_clerk_user(&identity))
                .await
                .unwrap()
                .is_none()
        );
        let persisted = auth.resolve_clerk_user(&identity).await.unwrap().user;
        assert_eq!(
            assert_round_trips(1, auth.resolve_existing_clerk_user(&identity))
                .await
                .unwrap(),
            Some(persisted.clone())
        );
        identity.email = Some(" Changed@Example.com ".into());
        let changed = assert_round_trips(1, auth.resolve_existing_clerk_user(&identity))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(changed.id, persisted.id);
        assert_eq!(changed.email, "changed@example.com");
        assert_eq!(
            super::super::auth::load_user_by_id(store.db.as_ref(), &persisted.id)
                .await
                .unwrap(),
            persisted
        );
        auth.resolve_clerk_user(&ExternalIdentity {
            subject: "other".into(),
            ..identity.clone()
        })
        .await
        .unwrap();
        let conflict = assert_round_trips(1, auth.resolve_existing_clerk_user(&identity))
            .await
            .unwrap_err();
        assert_eq!(conflict.kind, PostgresErrorKind::Conflict);
        assert_eq!(
            conflict.message,
            "verified email belongs to another Scope user"
        );
        identity.subject = "unlinked".into();
        assert!(
            assert_round_trips(1, auth.resolve_existing_clerk_user(&identity))
                .await
                .unwrap()
                .is_none()
        );
        for email in [None, Some(" ".into()), Some("valid@example.com".into())] {
            identity.email = email;
            identity.email_verified = identity.email.as_deref() != Some("valid@example.com");
            let error = assert_round_trips(0, auth.resolve_existing_clerk_user(&identity))
                .await
                .unwrap_err();
            assert_eq!(error.kind, PostgresErrorKind::Unauthenticated);
            assert_eq!(error.message, "verified email required");
        }
        let db = MockDatabase::new(DatabaseBackend::Postgres)
            .append_query_results([[std::collections::BTreeMap::from([(
                "u_id",
                sea_orm::Value::String(None),
            )])]])
            .into_connection();
        let error = existing_identity_user(&db, &identity, "valid@example.com")
            .await
            .unwrap_err();
        assert_eq!(error.kind, PostgresErrorKind::Internal);
        assert_eq!(error.message, "signed-in user was not persisted");
    }

    #[tokio::test]
    async fn concurrent_subjects_merge_the_same_verified_email() {
        let target = TestDatabaseTarget::required().unwrap();
        let store = MetadataStore::connect_fresh_for_tests(&target).unwrap();
        let identities = (0..6)
            .map(|index| ExternalIdentity {
                provider: "clerk".to_string(),
                subject: format!("subject-{index}"),
                email: Some("Shared@Example.com".to_string()),
                email_verified: true,
            })
            .collect();

        let resolutions = resolve_concurrently(store.clone(), identities).await;

        assert!(
            resolutions
                .iter()
                .all(|resolution| resolution.user.id == resolutions[0].user.id)
        );
        assert_eq!(
            resolutions
                .iter()
                .filter(|resolution| resolution.created)
                .count(),
            1
        );
        assert_eq!(store.auth().user_count_for_tests().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn concurrent_subjects_allocate_unique_preferred_handles() {
        let target = TestDatabaseTarget::required().unwrap();
        let store = MetadataStore::connect_fresh_for_tests(&target).unwrap();
        let identities = (0..6)
            .map(|index| ExternalIdentity {
                provider: "clerk".to_string(),
                subject: format!("subject-{index}"),
                email: Some(format!("shared@{index}.example.com")),
                email_verified: true,
            })
            .collect();

        let resolutions = resolve_concurrently(store, identities).await;
        let user_ids = resolutions
            .iter()
            .map(|resolution| &resolution.user.id)
            .collect::<HashSet<_>>();
        let handles = resolutions
            .iter()
            .map(|resolution| &resolution.user.handle)
            .collect::<HashSet<_>>();

        assert_eq!(user_ids.len(), resolutions.len());
        assert_eq!(handles.len(), resolutions.len());
        assert!(resolutions.iter().all(|resolution| resolution.created));
        assert!(handles.contains(&"shared".to_string()));
        assert!(handles.iter().all(|handle| handle.starts_with("shared")));
    }

    #[tokio::test]
    async fn reserved_preferred_handles_are_allocated_with_a_suffix() {
        for reserved in scope_domain::account::handles::RESERVED_HANDLES {
            let db = MockDatabase::new(DatabaseBackend::Postgres)
                .append_query_results([Vec::<entities::user::Model>::new()])
                .into_connection();

            assert_eq!(
                unique_user_handle(&db, reserved, "scope-user")
                    .await
                    .unwrap(),
                format!("{reserved}-2")
            );
        }
    }
}
