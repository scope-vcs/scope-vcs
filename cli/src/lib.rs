pub mod api;
pub mod auth;
pub mod build;
pub mod clone;
pub(crate) mod context;
pub mod error;
pub mod execution;
pub mod git_credential;
pub(crate) mod git_repo;
pub(crate) mod git_transport;
pub mod git_version;
pub mod home;
pub mod init;
pub mod inspection;
pub mod licenses;
pub mod local_dependency_analysis;
pub mod login;
pub mod native_vcs;
pub mod progress;
pub mod pull;
pub mod push;
pub mod repo_config;
pub(crate) mod repository_views;
pub mod request;
pub(crate) mod review;
pub mod theme;
pub mod view;
pub mod visibility;
pub mod workspace;

mod atomic_file;
mod display;
mod layout;

pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod test_support;
