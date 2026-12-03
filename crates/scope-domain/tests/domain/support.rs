use scope_domain::{
    policy::{LabelRule, ScopePath},
    repository::{
        RepoLifecycleState,
        access::{RepositoryAccess, repository_access_for_user_id},
        collaboration::RepositoryMemberPermissions,
    },
    views::{ViewDefinition, ViewId, ViewReaders, ViewZones, Views, ZoneId},
};

pub(crate) const OWNER: &str = "user_owner";

pub(crate) fn public() -> ViewId {
    ViewId::parse("public").unwrap()
}

pub(crate) fn private() -> ViewId {
    ViewId::parse("private").unwrap()
}

pub(crate) fn zone(id: &str) -> ZoneId {
    ZoneId::parse(id).unwrap()
}

pub(crate) fn public_zone() -> ZoneId {
    zone("public")
}

pub(crate) fn private_zone() -> ZoneId {
    zone("private")
}

pub(crate) fn assigned_view(id: &str, name: &str, zones: &[&str]) -> ViewDefinition {
    ViewDefinition {
        id: ViewId::parse(id).unwrap(),
        name: name.into(),
        zones: ViewZones::Some(zones.iter().map(|id| zone(id)).collect()),
        readers: ViewReaders::Assigned,
    }
}

pub(crate) fn builtin_views_with(zones: &[&str], custom: Vec<ViewDefinition>) -> Views {
    Views::new(
        zones.iter().map(|id| zone(id)).collect(),
        Views::builtin().iter().cloned().chain(custom).collect(),
    )
    .unwrap()
}

pub(crate) fn public_rule(path: ScopePath) -> LabelRule {
    LabelRule {
        path,
        zone: public_zone(),
    }
}

pub(crate) fn private_rule(path: ScopePath) -> LabelRule {
    LabelRule {
        path,
        zone: private_zone(),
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
