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
}
