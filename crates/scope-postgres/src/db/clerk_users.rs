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
