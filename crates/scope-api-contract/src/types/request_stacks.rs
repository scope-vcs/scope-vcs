use crate::{CommitFileResponse, GitOid, RequestRevisionInspectionState};
use scope_domain::requests::RequestStackStatus as DomainRequestStackStatus;

contract_types! {
    #[derive(Eq, PartialEq)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub enum RequestBase {
        Main {
            #[cfg_attr(
                feature = "ts",
                schemars(with = "crate::git_oid::GitOidSchema"),
                ts(as = "crate::git_oid::GitOidSchema")
            )]
            review_base_oid: GitOid,
        },
        Request {
            request_id: String,
            revision_id: String,
            #[cfg_attr(
                feature = "ts",
                schemars(with = "crate::git_oid::GitOidSchema"),
                ts(as = "crate::git_oid::GitOidSchema")
            )]
            head_oid: GitOid,
        },
    }
}

impl TryFrom<scope_domain::requests::RequestBase> for RequestBase {
    type Error = crate::GitOidParseError;

    fn try_from(base: scope_domain::requests::RequestBase) -> Result<Self, Self::Error> {
        match base {
            scope_domain::requests::RequestBase::Main { review_base_oid } => Ok(Self::Main {
                review_base_oid: review_base_oid.try_into()?,
            }),
            scope_domain::requests::RequestBase::Request {
                request_id,
                revision_id,
                head_oid,
            } => Ok(Self::Request {
                request_id,
                revision_id,
                head_oid: head_oid.try_into()?,
            }),
        }
    }
}

impl From<RequestBase> for scope_domain::requests::RequestBase {
    fn from(base: RequestBase) -> Self {
        match base {
            RequestBase::Main { review_base_oid } => Self::Main {
                review_base_oid: review_base_oid.as_str().to_string(),
            },
            RequestBase::Request {
                request_id,
                revision_id,
                head_oid,
            } => Self::Request {
                request_id,
                revision_id,
                head_oid: head_oid.as_str().to_string(),
            },
        }
    }
}

wire_enum!(
    #[serde(rename_all = "snake_case")]
    RequestStackStatus => DomainRequestStackStatus {
        Main,
        WaitingForParent,
        ParentExtended,
        ParentRewritten,
        ParentClosed,
        AncestorBlocked,
        IntegrationConflict,
        NeedsMainUpdate,
    }
);

contract_types! {
    #[derive(Copy, Eq, PartialEq)]
    #[serde(rename_all = "snake_case")]
    pub enum RequestComparisonMode {
        Request,
        Push,
        Commit,
    }

    pub struct RequestComparisonResponse {
        pub revision_id: String,
        pub mode: RequestComparisonMode,
        #[cfg_attr(
            feature = "ts",
            schemars(with = "Option<crate::git_oid::GitOidSchema>"),
            ts(as = "Option<crate::git_oid::GitOidSchema>")
        )]
        pub base_oid: Option<GitOid>,
        #[cfg_attr(
            feature = "ts",
            schemars(with = "Option<crate::git_oid::GitOidSchema>"),
            ts(as = "Option<crate::git_oid::GitOidSchema>")
        )]
        pub head_oid: Option<GitOid>,
        pub files: Vec<CommitFileResponse>,
        pub inspection: RequestRevisionInspectionState,
    }

    pub struct RequestStackNodeResponse {
        pub id: String,
        pub handle: String,
        pub title: String,
        pub state: crate::RequestState,
        pub stack_status: RequestStackStatus,
        pub stack_depth: u32,
        #[cfg_attr(
            feature = "ts",
            schemars(with = "crate::git_oid::GitOidSchema"),
            ts(as = "crate::git_oid::GitOidSchema")
        )]
        pub head_oid: GitOid,
        pub current_revision_id: Option<String>,
    }

    #[serde(tag = "kind", rename_all = "snake_case")]
    pub enum RequestStackParentResponse {
        Available { request: RequestStackNodeResponse },
        Unavailable,
    }

    pub struct RequestChildrenPageResponse {
        pub requests: Vec<RequestStackNodeResponse>,
        pub next_cursor: Option<String>,
    }

    pub struct RequestStackNavigationResponse {
        pub parent: Option<RequestStackParentResponse>,
        pub ancestors: Vec<RequestStackNodeResponse>,
        pub ancestors_unavailable: bool,
        pub children: RequestChildrenPageResponse,
    }
}
