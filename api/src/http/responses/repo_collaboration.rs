use super::RepoSummaryResponse;
use scope_api_contract::{RepositoryInviteState, RepositoryMemberPermissions};
use scope_domain::{
    account::UserAccount,
    repo_collaboration::{RepositoryInviteLanding, RepositoryInviteViewer},
    repo_invite_email::{RepositoryInviteEmail, RepositoryInviteEmailState},
    repository::RepoRecord,
    repository::collaboration::{RepositoryInvite, RepositoryMember},
};
use scope_postgres::db::RepositoryCollaborationRead;
use serde::Serialize;

api_structs! {
    Serialize RepositoryCollaborationResponse {
        members: Vec<RepositoryMemberResponse>,
        invites: Vec<RepositoryInviteResponse>,
    }
    Serialize RepositoryMemberResponse {
        user_id: String,
        handle: String,
        email: String,
        permissions: RepositoryMemberPermissions,
        created_at_unix: u64,
        updated_at_unix: u64,
    }
    Serialize RepositoryInviteResponse {
        id: String,
        invited_email: String,
        permissions: RepositoryMemberPermissions,
        state: RepositoryInviteState,
        expires_at_unix: u64,
        email: Option<RepositoryInviteEmailResponse>,
    }
    Serialize RepositoryInviteEmailResponse {
        state: RepositoryInviteEmailStateResponse,
        requested_at_unix: u64,
    }
    Deserialize CreateRepositoryInviteRequest {
        email: String,
        permissions: RepositoryMemberPermissions,
    }
    Deserialize UpdateRepositoryMemberRequest { permissions: RepositoryMemberPermissions }
    Serialize RepositoryInviteLinkResponse { invite_url: String }
    Serialize AcceptRepositoryInviteResponse {
        repo: RepoSummaryResponse,
        member: RepositoryMemberResponse,
    }
}

response_enum!(RepositoryInviteEmailStateResponse => RepositoryInviteEmailState {
    Queued, Sent, Failed,
});

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
#[cfg_attr(feature = "type-export", derive(schemars::JsonSchema, ts_rs::TS))]
#[cfg_attr(feature = "type-export", ts(tag = "status", rename_all = "snake_case"))]
pub(crate) enum RepositoryInviteLandingResponse {
    Open {
        viewer: RepositoryInviteViewerResponse,
        viewer_email: Option<String>,
        owner_handle: String,
        repo_name: String,
        invited_email: String,
        permissions: RepositoryMemberPermissions,
        expires_at_unix: u64,
    },
    Member {
        owner_handle: String,
        repo_name: String,
    },
    Expired {
        owner_handle: String,
        repo_name: String,
    },
    Revoked,
    AccessRemoved,
    Used,
    Invalid,
}

response_enum!(RepositoryInviteViewerResponse => RepositoryInviteViewer {
    Ready, SignedOut, WrongAccount, EmailUnverified,
});

pub(crate) fn repository_collaboration_response(
    read: &RepositoryCollaborationRead,
    now_unix: u64,
) -> RepositoryCollaborationResponse {
    let mut members = read
        .collaboration
        .members
        .iter()
        .filter_map(|member| {
            read.users
                .get(&member.user_id)
                .map(|user| repository_member_response(member, user))
        })
        .collect::<Vec<_>>();
    members.sort_by(|left, right| {
        left.email
            .cmp(&right.email)
            .then(left.user_id.cmp(&right.user_id))
    });

    let mut invites = read
        .collaboration
        .invitations
        .iter()
        .map(|invite| {
            repository_invite_response(invite, read.invite_emails.get(&invite.id), now_unix)
        })
        .collect::<Vec<_>>();
    invites.sort_by(|left, right| {
        left.invited_email
            .cmp(&right.invited_email)
            .then(left.id.cmp(&right.id))
    });

    RepositoryCollaborationResponse { members, invites }
}

pub(crate) fn repository_member_response(
    member: &RepositoryMember,
    user: &UserAccount,
) -> RepositoryMemberResponse {
    RepositoryMemberResponse {
        user_id: member.user_id.clone(),
        handle: user.handle.clone(),
        email: user.email.clone(),
        permissions: member.permissions.clone().into(),
        created_at_unix: member.created_at_unix,
        updated_at_unix: member.updated_at_unix,
    }
}

pub(crate) fn repository_invite_response(
    invite: &RepositoryInvite,
    email: Option<&RepositoryInviteEmail>,
    now_unix: u64,
) -> RepositoryInviteResponse {
    RepositoryInviteResponse {
        id: invite.id.clone(),
        invited_email: invite.invited_email.clone(),
        permissions: invite.permissions.clone().into(),
        state: invite.state(now_unix).into(),
        expires_at_unix: invite.expires_at_unix,
        email: email.map(|email| RepositoryInviteEmailResponse {
            state: email.state.into(),
            requested_at_unix: email.created_at_unix,
        }),
    }
}

pub(crate) fn repository_invite_landing_response(
    landing: RepositoryInviteLanding,
    repo: &RepoRecord,
    invite: &RepositoryInvite,
    viewer: Option<&UserAccount>,
) -> RepositoryInviteLandingResponse {
    let owner_handle = repo.owner_handle.clone();
    let repo_name = repo.name.clone();
    match landing {
        RepositoryInviteLanding::Open(viewer_state) => RepositoryInviteLandingResponse::Open {
            viewer: viewer_state.into(),
            viewer_email: viewer.map(|viewer| viewer.email.clone()),
            owner_handle,
            repo_name,
            invited_email: invite.invited_email.clone(),
            permissions: invite.permissions.clone().into(),
            expires_at_unix: invite.expires_at_unix,
        },
        RepositoryInviteLanding::Member => RepositoryInviteLandingResponse::Member {
            owner_handle,
            repo_name,
        },
        RepositoryInviteLanding::Expired => RepositoryInviteLandingResponse::Expired {
            owner_handle,
            repo_name,
        },
        RepositoryInviteLanding::Revoked => RepositoryInviteLandingResponse::Revoked,
        RepositoryInviteLanding::AccessRemoved => RepositoryInviteLandingResponse::AccessRemoved,
        RepositoryInviteLanding::Used => RepositoryInviteLandingResponse::Used,
    }
}
