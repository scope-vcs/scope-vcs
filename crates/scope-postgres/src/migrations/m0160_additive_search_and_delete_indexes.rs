use super::index_builds::{NewIndex, create_missing};
use sea_orm::DbErr;
use sea_orm_migration::{MigrationName, MigrationTrait, SchemaManager};

pub(super) const NAME: &str = "m0160_additive_search_and_delete_indexes";
pub(super) const INDEXES: &[NewIndex] = &[
    NewIndex {
        name: "idx_scope_requests_search",
        on: "scope_requests USING gin (
                title public.gin_trgm_ops,
                description_markdown public.gin_trgm_ops,
                ask_text_markdown public.gin_trgm_ops,
                name public.gin_trgm_ops
             ) WITH (gin_pending_list_limit = 512)",
    },
    NewIndex {
        name: "idx_scope_requests_current_check_evaluation",
        on: "scope_requests (current_check_evaluation_id)
             WHERE current_check_evaluation_id IS NOT NULL",
    },
    NewIndex {
        name: "idx_scope_request_discussion_replies_quoted",
        on: "scope_request_discussion_replies (reply_to_reply_id)
             WHERE reply_to_reply_id IS NOT NULL",
    },
    NewIndex {
        name: "idx_scope_request_auto_merge_request",
        on: "scope_request_auto_merge_intents (request_id)",
    },
    NewIndex {
        name: "idx_scope_requests_parent_revision",
        on: "scope_requests (parent_request_id, parent_revision_id)
             WHERE parent_request_id IS NOT NULL",
    },
    NewIndex {
        name: "idx_scope_request_revisions_parent_revision",
        on: "scope_request_revisions (parent_request_id, parent_revision_id)
             WHERE parent_request_id IS NOT NULL",
    },
    NewIndex {
        name: "idx_scope_vcs_request_revisions_repo",
        on: "scope_vcs_request_revisions (repo_id)",
    },
];

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        NAME
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        create_missing(manager.get_connection(), INDEXES).await
    }
}
