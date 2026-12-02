use scope_domain::{
    policy::{LabelRule, ScopePath},
    repository::{
        RepoLifecycleState,
        access::{RepositoryAccess, repository_access_for_user_id},
        collaboration::RepositoryMemberPermissions,
    },
    views::{ViewId, Views},
};

pub(crate) const OWNER: &str = "user_owner";

pub(crate) fn public() -> ViewId {
    ViewId::parse("public").unwrap()
}

pub(crate) fn private() -> ViewId {
    ViewId::parse("private").unwrap()
}

pub(crate) fn public_rule(path: ScopePath) -> LabelRule {
    LabelRule {
        path,
        view: public(),
    }
}

pub(crate) fn private_rule(path: ScopePath) -> LabelRule {
    LabelRule {
        path,
        view: private(),
    }
}

pub(crate) fn owner() -> RepositoryAccess {
    repository_access_for_user_id(
        OWNER,
        RepoLifecycleState::Ready,
        None,
        OWNER,
        &Views::builtin(),
    )
}

pub(crate) fn member() -> RepositoryAccess {
    repository_access_for_user_id(
        OWNER,
        RepoLifecycleState::Ready,
        Some(RepositoryMemberPermissions::read_only(private())),
        "user_member",
        &Views::builtin(),
    )
}

pub(crate) fn outsider() -> RepositoryAccess {
    repository_access_for_user_id(
        OWNER,
        RepoLifecycleState::Ready,
        None,
        "user_outsider",
        &Views::builtin(),
    )
}
