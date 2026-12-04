use super::{RepoLifecycleState, RepoRecord, Repository, RepositoryIncarnation};
use crate::{
    repository::collaboration::RepositoryMemberPermissions,
    views::{ViewId, Views},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepositoryActor {
    Public,
    Member,
    Owner,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepositoryAccess {
    pub actor: RepositoryActor,
    pub view: Option<ViewId>,
    pub can_push: bool,
    pub can_change_file_visibility: bool,
    pub can_manage_members: bool,
    pub can_delete_repo: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepositoryAccessContext {
    pub record: RepoRecord,
    pub access: RepositoryAccess,
    pub views: Views,
}

impl RepositoryAccessContext {
    pub fn incarnation(&self) -> RepositoryIncarnation {
        self.record.incarnation()
    }

    pub fn can_read_view(&self, view: &ViewId) -> bool {
        self.access.can_read_view(&self.views, view)
    }

    pub fn reads_full_view(&self) -> bool {
        self.access.reads_full_view(&self.views)
    }

    pub fn ensure_run_reader(&self) -> Result<(), crate::error::DomainError> {
        self.access.ensure_run_reader(&self.views)
    }

    pub fn ensure_member(&self) -> Result<(), crate::error::DomainError> {
        if self.access.is_maintainer() {
            Ok(())
        } else {
            Err(crate::error::DomainError::forbidden(
                "repo membership required",
            ))
        }
    }

    pub fn ensure_owner(&self) -> Result<(), crate::error::DomainError> {
        if self.access.actor == RepositoryActor::Owner {
            Ok(())
        } else {
            Err(crate::error::DomainError::forbidden("owner role required"))
        }
    }

    pub fn can_read(&self, public_files_visible: bool) -> bool {
        can_read_repository(
            self.record.lifecycle_state,
            &self.access,
            public_files_visible,
        )
    }
}

pub fn can_read_repository(
    lifecycle_state: RepoLifecycleState,
    access: &RepositoryAccess,
    public_files_visible: bool,
) -> bool {
    match access.actor {
        RepositoryActor::Owner => true,
        RepositoryActor::Member => lifecycle_state == RepoLifecycleState::Ready,
        RepositoryActor::Public => {
            lifecycle_state == RepoLifecycleState::Ready && public_files_visible
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MainPushMode {
    Denied,
    FirstPush,
    Ready,
    ThroughView(ViewId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepositoryPushPolicy {
    pub access: RepositoryAccess,
    pub mode: MainPushMode,
}

impl RepositoryAccess {
    pub fn main_push_mode(
        &self,
        lifecycle_state: RepoLifecycleState,
        views: &Views,
    ) -> MainPushMode {
        if lifecycle_state == RepoLifecycleState::AwaitingFirstPush
            && self.actor == RepositoryActor::Owner
        {
            MainPushMode::FirstPush
        } else if lifecycle_state != RepoLifecycleState::Ready
            || !self.can_push
            || !self.is_maintainer()
        {
            MainPushMode::Denied
        } else {
            match &self.view {
                Some(view) if views.is_full(view) => MainPushMode::Ready,
                Some(view) if views.get(view).is_some() => MainPushMode::ThroughView(view.clone()),
                Some(_) | None => MainPushMode::Denied,
            }
        }
    }

    pub fn is_maintainer(&self) -> bool {
        matches!(self.actor, RepositoryActor::Owner | RepositoryActor::Member)
    }

    pub fn visible_version(&self, version: u64) -> u64 {
        if self.actor == RepositoryActor::Public {
            0
        } else {
            version
        }
    }

    pub fn reader_view(&self) -> Option<&ViewId> {
        self.view.as_ref()
    }

    pub fn required_reader_view(&self) -> Result<&ViewId, crate::error::DomainError> {
        self.reader_view()
            .ok_or_else(|| crate::error::DomainError::forbidden("view access required"))
    }

    pub fn can_read_view(&self, views: &Views, view: &ViewId) -> bool {
        views.get(view).is_some()
            && self
                .reader_view()
                .is_some_and(|reader| views.may_read_view(reader, view))
    }

    pub fn reads_full_view(&self, views: &Views) -> bool {
        self.can_read_view(views, views.full())
    }

    pub fn ensure_run_reader(&self, views: &Views) -> Result<(), crate::error::DomainError> {
        if self.reads_full_view(views) {
            Ok(())
        } else {
            Err(crate::error::DomainError::forbidden(
                "repository runs need the repository's full view",
            ))
        }
    }

    pub fn full_view_reader(views: &Views) -> Self {
        Self {
            actor: RepositoryActor::Member,
            view: Some(views.full().clone()),
            can_push: false,
            can_change_file_visibility: false,
            can_manage_members: false,
            can_delete_repo: false,
        }
    }

    pub fn anonymous(views: &Views) -> Self {
        Self {
            actor: RepositoryActor::Public,
            view: views.anyone().cloned(),
            can_push: false,
            can_change_file_visibility: false,
            can_manage_members: false,
            can_delete_repo: false,
        }
    }
}

pub fn repository_access_for_user_id(
    owner_user_id: &str,
    lifecycle_state: RepoLifecycleState,
    member_permissions: Option<RepositoryMemberPermissions>,
    user_id: &str,
    views: &Views,
) -> RepositoryAccess {
    let ready = lifecycle_state == RepoLifecycleState::Ready;
    if owner_user_id == user_id {
        return RepositoryAccess {
            actor: RepositoryActor::Owner,
            view: Some(views.full().clone()),
            can_push: ready,
            can_change_file_visibility: true,
            can_manage_members: ready,
            can_delete_repo: true,
        };
    }

    let Some(permissions) = member_permissions else {
        return RepositoryAccess::anonymous(views);
    };
    RepositoryAccess {
        actor: RepositoryActor::Member,
        view: Some(permissions.view),
        can_push: ready && permissions.can_push,
        can_change_file_visibility: ready && permissions.can_change_file_visibility,
        can_manage_members: false,
        can_delete_repo: false,
    }
}

pub fn repository_push_policy_for_user_id(
    owner_user_id: &str,
    lifecycle_state: RepoLifecycleState,
    member_permissions: Option<RepositoryMemberPermissions>,
    user_id: &str,
    views: &Views,
) -> RepositoryPushPolicy {
    let access = repository_access_for_user_id(
        owner_user_id,
        lifecycle_state,
        member_permissions,
        user_id,
        views,
    );
    let mode = access.main_push_mode(lifecycle_state, views);
    RepositoryPushPolicy { access, mode }
}

impl Repository {
    pub fn access_for_user_id(&self, user_id: &str) -> RepositoryAccess {
        repository_access_for_user_id(
            &self.record.owner_user_id,
            self.record.lifecycle_state,
            self.member_for_user(user_id)
                .map(|member| member.permissions.clone()),
            user_id,
            self.repo_config.views(),
        )
    }

    pub fn can_read_view(&self, access: &RepositoryAccess, view: &ViewId) -> bool {
        access.can_read_view(self.repo_config.views(), view)
    }

    pub fn push_policy_for_user_id(&self, user_id: &str) -> RepositoryPushPolicy {
        repository_push_policy_for_user_id(
            &self.record.owner_user_id,
            self.record.lifecycle_state,
            self.member_for_user(user_id)
                .map(|member| member.permissions.clone()),
            user_id,
            self.repo_config.views(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_viewers_never_see_the_change_version() {
        assert_eq!(
            RepositoryAccess::anonymous(&crate::views::Views::builtin()).visible_version(7),
            0
        );
        let owner = repository_access_for_user_id(
            "owner",
            RepoLifecycleState::Ready,
            None,
            "owner",
            &crate::views::Views::builtin(),
        );
        assert_eq!(owner.visible_version(7), 7);
        assert_eq!(owner.view, Some(Views::builtin().full().clone()));
        let member = repository_access_for_user_id(
            "owner",
            RepoLifecycleState::Ready,
            Some(RepositoryMemberPermissions::read_only(ViewId::private())),
            "member",
            &crate::views::Views::builtin(),
        );
        assert_eq!(member.visible_version(7), 7);
        assert_eq!(member.view, Some(ViewId::private()));
        let public_member = repository_access_for_user_id(
            "owner",
            RepoLifecycleState::Ready,
            Some(RepositoryMemberPermissions {
                view: ViewId::public(),
                ..RepositoryMemberPermissions::read_only(ViewId::private())
            }),
            "member",
            &crate::views::Views::builtin(),
        );
        assert_eq!(public_member.view, Some(ViewId::public()));
    }

    #[test]
    fn anonymous_readers_read_the_anyone_view_or_nothing() {
        let views = Views::builtin();
        let public = RepositoryAccess::anonymous(&crate::views::Views::builtin());
        assert!(public.can_read_view(&views, &ViewId::public()));
        assert!(!public.can_read_view(&views, &ViewId::private()));
        let private_only = Views::new(
            vec![crate::views::ZoneId::private()],
            vec![views.get(&ViewId::private()).unwrap().clone()],
        )
        .unwrap();
        assert!(!public.can_read_view(&private_only, &ViewId::public()));
        let owner = repository_access_for_user_id(
            "owner",
            RepoLifecycleState::Ready,
            None,
            "owner",
            &crate::views::Views::builtin(),
        );
        assert!(owner.can_read_view(&private_only, &ViewId::private()));
        assert!(!owner.can_read_view(&private_only, &ViewId::public()));
    }

    #[test]
    fn repository_readability_follows_actor_and_lifecycle() {
        let owner = repository_access_for_user_id(
            "owner",
            RepoLifecycleState::Ready,
            None,
            "owner",
            &crate::views::Views::builtin(),
        );
        let member = repository_access_for_user_id(
            "owner",
            RepoLifecycleState::Ready,
            Some(RepositoryMemberPermissions::read_only(ViewId::private())),
            "member",
            &crate::views::Views::builtin(),
        );
        for state in [
            RepoLifecycleState::AwaitingFirstPush,
            RepoLifecycleState::Ready,
        ] {
            assert!(can_read_repository(state, &owner, false));
        }
        assert!(can_read_repository(
            RepoLifecycleState::Ready,
            &member,
            false
        ));
        assert!(!can_read_repository(
            RepoLifecycleState::AwaitingFirstPush,
            &member,
            true
        ));
        let public = RepositoryAccess::anonymous(&crate::views::Views::builtin());
        assert!(can_read_repository(
            RepoLifecycleState::Ready,
            &public,
            true
        ));
        assert!(!can_read_repository(
            RepoLifecycleState::Ready,
            &public,
            false
        ));
        assert!(!can_read_repository(
            RepoLifecycleState::AwaitingFirstPush,
            &public,
            true
        ));
    }

    #[test]
    fn main_push_policy_keeps_first_push_owner_only_and_honors_member_permissions() {
        let views = crate::requests::fixtures::views_with_agent();
        let agent = crate::requests::fixtures::agent();
        for (state, user, permissions, expected) in [
            (
                RepoLifecycleState::AwaitingFirstPush,
                "owner",
                None,
                MainPushMode::FirstPush,
            ),
            (
                RepoLifecycleState::Ready,
                "owner",
                None,
                MainPushMode::Ready,
            ),
            (
                RepoLifecycleState::AwaitingFirstPush,
                "visitor",
                None,
                MainPushMode::Denied,
            ),
            (
                RepoLifecycleState::Ready,
                "visitor",
                None,
                MainPushMode::Denied,
            ),
            (
                RepoLifecycleState::AwaitingFirstPush,
                "member",
                Some((true, ViewId::private())),
                MainPushMode::Denied,
            ),
            (
                RepoLifecycleState::Ready,
                "member",
                Some((true, ViewId::private())),
                MainPushMode::Ready,
            ),
            (
                RepoLifecycleState::Ready,
                "member",
                Some((false, ViewId::private())),
                MainPushMode::Denied,
            ),
            (
                RepoLifecycleState::AwaitingFirstPush,
                "member",
                Some((true, agent.clone())),
                MainPushMode::Denied,
            ),
            (
                RepoLifecycleState::Ready,
                "member",
                Some((true, agent.clone())),
                MainPushMode::ThroughView(agent.clone()),
            ),
            (
                RepoLifecycleState::Ready,
                "member",
                Some((false, agent)),
                MainPushMode::Denied,
            ),
        ] {
            let permissions = permissions.map(|(can_push, view)| RepositoryMemberPermissions {
                can_push,
                can_change_file_visibility: false,
                view,
            });
            let policy =
                repository_push_policy_for_user_id("owner", state, permissions, user, &views);
            assert_eq!(policy.mode, expected, "{state:?} {user}");
            assert_eq!(policy.access.main_push_mode(state, &views), expected);
        }
    }
}
