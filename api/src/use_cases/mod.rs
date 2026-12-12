pub(crate) mod account_deletion;
pub(crate) mod github;
pub(crate) mod invite_email_delivery;
pub(crate) mod repository_collaboration;
pub(crate) mod request_anchor_projection;
pub(crate) mod request_auto_merge;
pub(crate) mod request_checks;
pub(crate) mod request_diff_stats;
pub(crate) mod request_discussion_mutation;
pub(crate) mod request_lifecycle;
pub(crate) mod request_merge;
pub(crate) mod request_reopen;
pub(crate) mod request_revision_list;
#[cfg(test)]
pub(crate) mod request_test_fixtures;

pub(crate) mod request_base_publication;
