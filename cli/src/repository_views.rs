use crate::{
    api::{ApiSession, RepoSummaryResponse, get_repo_config},
    repo_config::default_scope_repo_config,
};
use anyhow::Context;
use scope_domain::{
    repo_config::{RepoConfig, RepoConfigFiles},
    views::Views,
};

pub fn repository_views(summary: &RepoSummaryResponse) -> anyhow::Result<Views> {
    serde_json::from_value(serde_json::json!({
        "zones": summary.zones,
        "views": summary.views,
    }))
    .context("validate repository views")
}

pub fn reads_full_view(summary: &RepoSummaryResponse) -> anyhow::Result<bool> {
    let views = repository_views(summary)?;
    Ok(summary
        .access
        .view
        .clone()
        .is_some_and(|view| views.is_full(&view.into())))
}

pub fn reader_repo_config(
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

pub fn summary_repo_config(views: Views) -> RepoConfig {
    let default = views.full_only_zone().clone();
    RepoConfig {
        views,
        files: RepoConfigFiles {
            default,
            rules: Vec::new(),
        },
        ..default_scope_repo_config()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(
        view: &str,
        zones: serde_json::Value,
        definitions: serde_json::Value,
    ) -> RepoSummaryResponse {
        serde_json::from_value(serde_json::json!({
            "description": null,
            "website_url": null,
            "id": "repo_one",
            "owner_handle": "owner",
            "name": "repo",
            "git_remote_url": "https://scope.example/git/private/owner/repo",
            "lifecycle_state": "Ready",
            "change_version": 1,
            "content_version": 1,
            "access": {
                "actor": "Member",
                "view": view,
                "can_push": false,
                "can_change_file_visibility": false,
                "can_manage_members": false,
                "can_delete_repo": false,
            },
            "zones": zones,
            "views": definitions,
            "open_request_count": 0,
        }))
        .unwrap()
    }

    fn agent_summary(view: &str) -> RepoSummaryResponse {
        summary(
            view,
            serde_json::json!(["public", "private", "agent"]),
            serde_json::json!([
                {"id": "public", "name": "Public", "zones": ["public"], "readers": "anyone"},
                {"id": "private", "name": "Private", "zones": "all", "readers": "assigned"},
                {"id": "agent", "name": "Agent", "zones": ["agent", "public"], "readers": "assigned"},
            ]),
        )
    }

    #[test]
    fn only_readers_of_the_full_view_read_the_repository_config() {
        assert!(reads_full_view(&agent_summary("private")).unwrap());
        assert!(!reads_full_view(&agent_summary("agent")).unwrap());
        assert!(!reads_full_view(&agent_summary("public")).unwrap());

        let custom: Views = serde_json::from_value(serde_json::json!({
            "zones": ["community", "vault"],
            "views": [
                {"id": "community", "name": "Community", "zones": ["community"], "readers": "anyone"},
                {"id": "maintainer", "name": "Maintainer", "zones": "all", "readers": "assigned"},
            ],
        }))
        .unwrap();
        let synthesized = summary_repo_config(custom);
        assert_eq!(synthesized.files.default.as_str(), "vault");
        assert!(synthesized.validate().is_ok());
    }
}
