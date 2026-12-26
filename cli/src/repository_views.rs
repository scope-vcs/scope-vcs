use crate::{
    api::{ApiSession, RepoSummaryResponse, get_repo_config},
    repo_config::default_scope_repo_config,
};
use anyhow::Context;
use scope_domain::{
    file_rules::FileRules,
    repo_config::{RepoConfig, RepoConfigFiles},
    views::Views,
};

pub(crate) fn repository_views(summary: &RepoSummaryResponse) -> anyhow::Result<Views> {
    serde_json::from_value(serde_json::json!({
        "zones": summary.zones,
        "views": summary.views,
    }))
    .context("validate repository views")
}

pub(crate) fn reads_full_view(summary: &RepoSummaryResponse) -> anyhow::Result<bool> {
    let views = repository_views(summary)?;
    Ok(summary
        .access
        .view
        .clone()
        .is_some_and(|view| views.is_full(&view.into())))
}

pub(crate) fn reader_repo_config(
    api: ApiSession<'_>,
    owner: &str,
    repo: &str,
    summary: &RepoSummaryResponse,
) -> anyhow::Result<RepoConfig> {
    if reads_full_view(summary)? {
        return Ok(get_repo_config(api, owner, repo)?.config);
    }
    Ok(summary_repo_config(repository_views(summary)?))
}

pub(crate) fn summary_repo_config(views: Views) -> RepoConfig {
    let default = views.full_only_zone().clone();
    RepoConfig {
        views,
        files: RepoConfigFiles {
            default,
            rules: FileRules::default(),
        },
        ..default_scope_repo_config()
    }
}
