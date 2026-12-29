use crate::after_commit::{AfterCommit, Wakeup};
use crate::config::public_app_origin;
use crate::{
    auth::{
        Viewer, generate_repository_invite_token, random_token, scope::require_clerk_scope_user,
        token_hash,
    },
    error::ApiError,
    http::extract::find_read_access,
    http::{
        extract::{CallerJson, RepoPath, ScopeCaller, ScopeUser, UserJson, WithBody},
        responses::*,
    },
    persistence::unix_now,
    repo_events::RepoChangeReason,
    state::AppState,
    use_cases::repository_collaboration::{
        accept_repository_invite as accept_invite, publish_committed_mutation,
        record_invite_created,
    },
};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use scope_domain::{
    account::UserAccount,
    repo_collaboration::{AcceptRepositoryInviteOutcome, repository_invite_landing},
    repository::access::RepositoryAccess,
    requests::{Request, RequestViewer, request_policy},
};
use scope_postgres::db::RepositoryCollaborationMutation;
use scope_product_analytics::{EventSource, InviteKind};

pub(crate) async fn list_repository_collaboration(
    State(state): State<AppState>,
    Path((owner, repo_name)): RepoPath,
    ScopeUser(user): ScopeUser,
) -> Result<Json<RepositoryCollaborationResponse>, ApiError> {
    let collaboration = state
        .metadata
        .repositories()
        .repository_collaboration(&owner, &repo_name, &user.id)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("repo {owner}/{repo_name} not found")))?;
    Ok(Json(repository_collaboration_response(
        &collaboration,
        unix_now()?,
    )))
}

pub(crate) async fn create_repository_invite(
    State(state): State<AppState>,
    Path((owner, repo_name)): RepoPath,
    WithBody(caller, Json(input)): CallerJson<CreateRepositoryInviteRequest>,
) -> Result<Json<RepositoryInviteResponse>, ApiError> {
    ensure_owner(&state, &caller.user, &owner, &repo_name).await?;
    let now = unix_now()?;
    let mutation = state
        .metadata
        .repositories()
        .create_repository_invite(scope_postgres::db::CreateRepositoryInviteMutation {
            owner,
            name: repo_name,
            owner_user: caller.user.clone(),
            invited_email: input.email,
            permissions: input.permissions.into(),
            invite_id: random_token("repo_invite_", "failed to generate invite id")?,
            email_id: random_token("invite_email_", "failed to generate email id")?,
            now_unix: now,
        })
        .await?;
    record_invite_created(
        &state,
        &mutation,
        &caller.user.id,
        InviteKind::Email,
        caller.source,
    );
    let response = published(
        &state,
        mutation,
        RepoChangeReason::InviteUpdated,
        |(invite, email)| repository_invite_response(&invite, email.as_ref(), now),
    )
    .await;
    state.after_commit([AfterCommit::Wake(Wakeup::InviteEmails)]);
    Ok(response)
}

pub(crate) async fn create_repository_invite_email(
    State(state): State<AppState>,
    Path((owner, repo_name, invite_id)): Path<(String, String, String)>,
    ScopeUser(user): ScopeUser,
) -> Result<Json<RepositoryInviteResponse>, ApiError> {
    ensure_owner(&state, &user, &owner, &repo_name).await?;
    let now = unix_now()?;
    let mutation = state
        .metadata
        .repositories()
        .request_repository_invite_email(scope_postgres::db::RequestRepositoryInviteEmailCommand {
            owner,
            name: repo_name,
            owner_user_id: user.id,
            invite_id,
            email_id: random_token("invite_email_", "failed to generate email id")?,
            now_unix: now,
        })
        .await?;
    let response = published(
        &state,
        mutation,
        RepoChangeReason::InviteUpdated,
        |(invite, email)| repository_invite_response(&invite, Some(&email), now),
    )
    .await;
    state.after_commit([AfterCommit::Wake(Wakeup::InviteEmails)]);
    Ok(response)
}

pub(crate) async fn create_repository_invite_link(
    State(state): State<AppState>,
    Path((owner, repo_name, invite_id)): Path<(String, String, String)>,
    caller: ScopeCaller,
) -> Result<Json<RepositoryInviteLinkResponse>, ApiError> {
    ensure_owner(&state, &caller.user, &owner, &repo_name).await?;
    let (secret, link_hash) = generate_repository_invite_token()?;
    let invite_url = repository_invite_url(&secret)?;
    let mutation = state
        .metadata
        .repositories()
        .issue_repository_invite_link(scope_postgres::db::IssueRepositoryInviteLinkCommand {
            owner,
            name: repo_name,
            owner_user_id: caller.user.id.clone(),
            invite_id,
            link_hash,
            now_unix: unix_now()?,
        })
        .await?;
    record_invite_created(
        &state,
        &mutation,
        &caller.user.id,
        InviteKind::Link,
        caller.source,
    );
    Ok(
        published(&state, mutation, RepoChangeReason::InviteUpdated, |_| {
            RepositoryInviteLinkResponse { invite_url }
        })
        .await,
    )
}

pub(crate) async fn update_repository_member(
    State(state): State<AppState>,
    Path((owner, repo_name, member_user_id)): Path<(String, String, String)>,
    WithBody(ScopeUser(user), Json(input)): UserJson<UpdateRepositoryMemberRequest>,
) -> Result<Json<RepositoryMemberResponse>, ApiError> {
    let now_unix = unix_now()?;
    ensure_owner(&state, &user, &owner, &repo_name).await?;
    let (mutation, waiting_to_merge) = state
        .metadata
        .repositories()
        .update_repository_member_permissions(
            scope_postgres::db::UpdateRepositoryMemberPermissionsCommand {
                owner,
                name: repo_name,
                owner_user_id: user.id,
                member_user_id: member_user_id.clone(),
                permissions: input.permissions.into(),
                now_unix,
            },
        )
        .await?;
    let incarnation = mutation.incarnation.clone();
    let member_user = state.metadata.repositories().user(&member_user_id).await?;
    let response = published(
        &state,
        mutation,
        RepoChangeReason::MemberPermissionsChanged,
        |member| repository_member_response(&member, &member_user),
    )
    .await;
    state.after_commit(
        waiting_to_merge
            .iter()
            .map(|request| AfterCommit::request_state(&incarnation, request)),
    );
    Ok(response)
}

pub(crate) async fn delete_repository_invite(
    State(state): State<AppState>,
    Path((owner, repo_name, invite_id)): Path<(String, String, String)>,
    ScopeUser(user): ScopeUser,
) -> Result<Json<RepositoryInviteResponse>, ApiError> {
    ensure_owner(&state, &user, &owner, &repo_name).await?;
    let now = unix_now()?;
    let mutation = state
        .metadata
        .repositories()
        .revoke_repository_invite(&owner, &repo_name, &user.id, &invite_id, now)
        .await?;
    Ok(published(
        &state,
        mutation,
        RepoChangeReason::InviteRevoked,
        |invite| repository_invite_response(&invite, None, now),
    )
    .await)
}

pub(crate) async fn delete_repository_member(
    State(state): State<AppState>,
    Path((owner, repo_name, member_user_id)): Path<(String, String, String)>,
    ScopeUser(user): ScopeUser,
) -> Result<Json<RepositoryMemberResponse>, ApiError> {
    let now_unix = unix_now()?;
    ensure_owner(&state, &user, &owner, &repo_name).await?;
    let (mutation, stopped_auto_merges) = state
        .metadata
        .repositories()
        .remove_repository_member(&owner, &repo_name, &user.id, &member_user_id, now_unix)
        .await?;
    crate::use_cases::request_auto_merge::after_auto_merges_stopped(&state, stopped_auto_merges);
    let member_user = state.metadata.repositories().user(&member_user_id).await?;
    Ok(published(
        &state,
        mutation,
        RepoChangeReason::MemberRemoved,
        |member| repository_member_response(&member, &member_user),
    )
    .await)
}

pub(crate) async fn get_repository_invite(
    State(state): State<AppState>,
    Path(token): Path<String>,
    viewer: Viewer,
) -> Result<Json<RepositoryInviteLandingResponse>, ApiError> {
    let viewer = viewer.account();
    let Some((repo, invite)) = state
        .metadata
        .repositories()
        .repository_invite_by_link_hash(&token_hash(&token))
        .await?
    else {
        return Ok(Json(RepositoryInviteLandingResponse::Invalid));
    };
    let landing = repository_invite_landing(&repo, &invite, viewer, unix_now()?);
    Ok(Json(repository_invite_landing_response(
        landing,
        &repo.record,
        &invite,
        viewer,
    )))
}

pub(crate) async fn accept_repository_invite(
    State(state): State<AppState>,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> Result<Json<AcceptRepositoryInviteResponse>, ApiError> {
    let user = require_clerk_scope_user(&state, &headers).await?;
    let git_origin = state.git_public_url.to_string();
    let now = unix_now()?;
    let (repo, outcome) = accept_invite(
        &state,
        &token_hash(&token),
        user.clone(),
        now,
        EventSource::Web,
    )
    .await?;
    let member = match outcome {
        AcceptRepositoryInviteOutcome::Accepted(member) => {
            state.after_commit([AfterCommit::repo_change(
                &repo.incarnation(),
                repo.record.change_version,
                RepoChangeReason::MemberAdded,
            )]);
            member
        }
        AcceptRepositoryInviteOutcome::AlreadyAccepted(member) => member,
    };
    let open_request_count =
        open_request_count_for_access(&state, &repo.record.id, repo.access.clone(), &repo.views)
            .await?;
    let summary = repo_summary_for_access(
        &repo.record,
        repo.access.clone(),
        &repo.views,
        open_request_count,
        &git_origin,
    )
    .ok_or_else(|| ApiError::internal_message("accepted invite member cannot read repo"))?;
    Ok(Json(AcceptRepositoryInviteResponse {
        repo: summary,
        member: repository_member_response(&member, &user),
    }))
}

async fn ensure_owner(
    state: &AppState,
    user: &UserAccount,
    owner: &str,
    repo_name: &str,
) -> Result<(), ApiError> {
    find_read_access(state, owner, repo_name, Some(&user.id))
        .await?
        .ensure_owner()?;
    Ok(())
}

async fn published<T, U>(
    state: &AppState,
    mutation: RepositoryCollaborationMutation<T>,
    reason: RepoChangeReason,
    response: impl FnOnce(T) -> U,
) -> Json<U> {
    Json(response(
        publish_committed_mutation(state, mutation, reason).await,
    ))
}

fn repository_invite_url(secret: &str) -> Result<String, ApiError> {
    let app_origin = public_app_origin("building repository invite URL")?;
    Ok(format!(
        "{}/invites/{secret}",
        app_origin.trim_end_matches('/')
    ))
}

async fn open_request_count_for_access(
    state: &AppState,
    repo_id: &str,
    access: RepositoryAccess,
    views: &scope_domain::views::Views,
) -> Result<usize, ApiError> {
    Ok(state
        .metadata
        .requests()
        .requests_by_repo_id(repo_id)
        .await?
        .into_iter()
        .filter(|request| request_counts_for_access(request, access.clone(), views))
        .count())
}

fn request_counts_for_access(
    request: &Request,
    access: RepositoryAccess,
    views: &scope_domain::views::Views,
) -> bool {
    request_policy(request, RequestViewer::new(access, None, false), views).counts_as_open
}
