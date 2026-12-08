mod after_commit;
pub mod app;
mod background_work;
pub mod maintenance_http;
pub mod state;

pub(crate) mod auth;
pub(crate) mod clerk_backend;
pub(crate) mod config;
#[cfg(any(test, feature = "local-dev"))]
#[path = "dev/seed.rs"]
pub(crate) mod demo_seed;
pub(crate) mod dependency_analysis;
#[cfg(feature = "local-dev")]
pub mod dev;
#[cfg(any(feature = "local-dev", feature = "smoke-seed"))]
mod env_guard;
pub(crate) mod error;
pub(crate) mod git;
pub(crate) mod git_compaction;
pub(crate) mod git_segment_recovery;
pub(crate) mod github;
pub(crate) mod http;
pub(crate) mod invite_mailer;
pub(crate) mod media_grants;
pub(crate) mod object_store_config;
pub(crate) mod operation_analytics;
pub(crate) mod persistence;
pub(crate) mod persistence_ids;
pub(crate) mod push_intents;
pub(crate) mod repo_access;
pub(crate) mod repo_events;
pub(crate) mod retention;
pub(crate) mod runtime_budgets;
mod runtime_role;
#[cfg(any(test, feature = "local-dev", feature = "smoke-seed"))]
pub(crate) mod seed_user;
#[cfg(feature = "smoke-seed")]
pub mod smoke_seed;
pub(crate) mod source_blob_cleanup;
mod storage_runtime;
pub(crate) mod use_cases;
pub(crate) mod vcs;

#[cfg(test)]
mod workflow_tests;

pub use app::{router, worker_router};
pub use background_work::BackgroundWork;
pub use runtime_role::RuntimeRole;
pub use state::AppState;
pub use vcs::backfill::{BackfillReport, backfill_native};

#[cfg(feature = "type-export")]
pub fn export_api_contract(output_path: &std::path::Path, schema_output_path: &std::path::Path) {
    http::type_exports::export_api_contract(output_path, schema_output_path);
}
