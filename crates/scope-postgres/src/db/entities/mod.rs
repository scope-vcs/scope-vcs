use crate::{
    db::integer_columns::{
        i32_to_u32, i64_to_u64, optional_i64_to_u64, optional_u64_to_i64, u32_to_i32, u64_to_i64,
    },
    db::{decode_json, encode_json},
    error::PostgresError,
    job_trace::QueuedTrace,
};
use scope_domain::policy::Policy;
use scope_domain::{
    account::UserAccount,
    content::{DEFAULT_GIT_FILE_MODE, SourceBlob},
    repo_actions::RepoStorageCleanup,
    repository::collaboration::{
        RepositoryCollaboration, RepositoryInvite, RepositoryMember, RepositoryMemberPermissions,
    },
    repository::{RepoLifecycleState, RepoRecord, Repository},
};
use sea_orm::entity::prelude::*;

pub(super) fn encode_enum<T: serde::Serialize>(value: T) -> Result<String, PostgresError> {
    match serde_json::to_value(value).map_err(PostgresError::internal)? {
        serde_json::Value::String(value) => Ok(value),
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::Array(_)
        | serde_json::Value::Object(_) => Err(PostgresError::internal_message(
            "enum did not serialize to string",
        )),
    }
}

mod auth;
mod collaboration;
mod github_accounts;
mod jobs;
mod references;
mod repositories;
mod request_auto_merge;
mod requests;

pub(super) fn decode_enum<T: serde::de::DeserializeOwned>(
    value: String,
) -> Result<T, PostgresError> {
    serde_json::from_value(serde_json::Value::String(value)).map_err(PostgresError::internal)
}

pub(super) use auth::{
    auth_identity, clerk_user_deletion, cli_browser_login, cli_device_login, cli_exchange_grant,
    cli_session, cli_session_retired_token, user,
};
pub(super) use collaboration::{
    repository_invite, repository_invite_email, repository_invite_link, repository_member,
};
pub(super) use github_accounts::{AuthorColumns, discussion_author, github_account};
pub(super) use jobs::{repo_storage_cleanup_job, source_blob_cleanup_job};
pub(super) use references::object_reference;
pub(crate) use repositories::repository;
pub(super) use request_auto_merge::request_auto_merge_intent;
pub(super) use requests::{
    request, request_attention_state, request_check_evaluation, request_claim, request_discussion,
    request_discussion_read_state, request_discussion_reply, request_event, request_invitee,
    request_link, request_rating, request_revision,
};
