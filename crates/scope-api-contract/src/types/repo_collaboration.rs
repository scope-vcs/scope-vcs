use crate::{RepoSummaryResponse, RepositoryInviteState, RepositoryMemberPermissions};
use scope_domain::{
    repo_collaboration::RepositoryInviteViewer, repo_invite_email::RepositoryInviteEmailState,
};

wire_enum!(
    #[serde(rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(rename_all = "snake_case"))]
    RepositoryInviteEmailStateResponse => RepositoryInviteEmailState {
    Queued, Sent, Failed,
}
);

wire_enum!(
    #[serde(rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(rename_all = "snake_case"))]
    RepositoryInviteViewerResponse => RepositoryInviteViewer {
    Ready, SignedOut, WrongAccount, EmailUnverified,
}
);

contract_types! {
    pub struct RepositoryCollaborationResponse {
        pub members: Vec<RepositoryMemberResponse>,
        pub invites: Vec<RepositoryInviteResponse>,
    }

    pub struct RepositoryMemberResponse {
        pub user_id: String,
        pub handle: String,
        pub email: String,
        pub permissions: RepositoryMemberPermissions,
        pub created_at_unix: u64,
        pub updated_at_unix: u64,
    }

    pub struct RepositoryInviteResponse {
        pub id: String,
        pub invited_email: String,
        pub permissions: RepositoryMemberPermissions,
        pub state: RepositoryInviteState,
        pub expires_at_unix: u64,
        pub email: Option<RepositoryInviteEmailResponse>,
    }

    pub struct RepositoryInviteEmailResponse {
        pub state: RepositoryInviteEmailStateResponse,
        pub requested_at_unix: u64,
    }

    pub struct CreateRepositoryInviteRequest {
        pub email: String,
        pub permissions: RepositoryMemberPermissions,
    }

    pub struct UpdateRepositoryMemberRequest {
        pub permissions: RepositoryMemberPermissions,
    }

    pub struct RepositoryInviteLinkResponse {
        pub invite_url: String,
    }

    pub struct AcceptRepositoryInviteResponse {
        pub repo: RepoSummaryResponse,
        pub member: RepositoryMemberResponse,
    }
}

contract_types! {
    #[serde(tag = "status", rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(tag = "status", rename_all = "snake_case"))]
    pub enum RepositoryInviteLandingResponse {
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
}
