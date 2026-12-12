use super::native_vcs::Native;
use super::*;
use scope_domain::{
    repo_config::RepoConfigFileRule,
    views::{ViewDefinition, ViewReaders, ViewZones, Views},
};

mod reads;

pub(super) const MEMBER_SUBJECT: &str = "user_agent_member";
const MEMBER_EMAIL: &str = "agent-member@example.com";
pub(super) const FILES: &[(&str, &str)] = &[
    ("/README.md", "readme\n"),
    ("/src/main.rs", "fn main() {}\n"),
    ("/src/lib.rs", "pub fn lib() {}\n"),
    ("/secret.md", "owner only\n"),
    ("/ops/run.sh", "echo run\n"),
];

pub(super) const GUIDE: (&str, &str) = ("/docs/guide.md", "guide\n");

pub(super) fn member_id() -> String {
    scope_postgres::db::scope_user_id_for_auth_identity("clerk", MEMBER_SUBJECT)
}

pub(super) fn member_bearer() -> String {
    bearer_header_for(MEMBER_SUBJECT, MEMBER_EMAIL)
}

fn view_reading(id: &str, name: &str, zones: &[&str]) -> ViewDefinition {
    ViewDefinition {
        id: view(id),
        name: name.to_string(),
        zones: ViewZones::Some(zones.iter().map(|id| zone(id)).collect()),
        readers: ViewReaders::Assigned,
    }
}

pub(super) fn custom_view(id: &str, name: &str, reads: &[&str]) -> ViewDefinition {
    let mut zones = reads.to_vec();
    zones.push(id);
    view_reading(id, name, &zones)
}

fn zoned_config(zones: &[&str], custom: Vec<ViewDefinition>, rules: &[(&str, &str)]) -> RepoConfig {
    let mut config = repo_config(zone("private"));
    let builtin = Views::builtin();
    config.views = Views::new(
        builtin
            .zones()
            .iter()
            .cloned()
            .chain(zones.iter().map(|id| zone(id)))
            .collect(),
        builtin.iter().cloned().chain(custom).collect(),
    )
    .unwrap();
    config.files.rules = std::iter::once(("/README.md", "public"))
        .chain(rules.iter().copied())
        .map(|(path, label)| RepoConfigFileRule {
            path: path.to_string(),
            zone: zone(label),
        })
        .collect();
    config
}

pub(super) fn config_with(custom: Vec<ViewDefinition>, rules: &[(&str, &str)]) -> RepoConfig {
    let zones = custom
        .iter()
        .map(|definition| definition.id.as_str().to_string())
        .collect::<Vec<_>>();
    zoned_config(
        &zones.iter().map(String::as_str).collect::<Vec<_>>(),
        custom,
        rules,
    )
}

fn agent_config(name: &str, includes: &[&str]) -> RepoConfig {
    config_with(
        vec![custom_view("agent", name, includes)],
        &[("/src/**", "agent")],
    )
}

fn agent_and_ops_config() -> RepoConfig {
    config_with(
        vec![
            custom_view("agent", "Agent", &["public", "ops"]),
            custom_view("ops", "Ops", &[]),
        ],
        &[("/src/**", "agent"), ("/ops/**", "ops")],
    )
}

fn with_docs(mut config: RepoConfig, docs_zone: &str) -> RepoConfig {
    config.files.rules.push(RepoConfigFileRule {
        path: "/docs/**".to_string(),
        zone: zone(docs_zone),
    });
    config
}

fn with_guide() -> Vec<(&'static str, &'static str)> {
    FILES.iter().copied().chain([GUIDE]).collect()
}

async fn add_member(state: &AppState) {
    let identity = (MEMBER_SUBJECT, "agent-member", MEMBER_EMAIL);
    add_test_member(state, identity, member_permissions(false, false)).await;
}

pub(super) async fn assign_member(state: &AppState, member_view: &str, can_push: bool) {
    let permissions = serde_json::json!({
        "permissions": {
            "can_push": can_push,
            "can_change_file_visibility": false,
            "view": member_view,
        }
    });
    let uri = format!("/v1/repos/owner/repo/members/{}", member_id());
    state.patch(uri, &bearer_header(), permissions).ok().await;
}

pub(super) async fn agent_state() -> AppState {
    let config = with_docs(agent_config("Agent", &["public"]), "public");
    let state = configured_state(config).await;
    seed_main(&state, "initial", &with_guide()).await;
    add_member(&state).await;
    assign_member(&state, "agent", false).await;
    state
}

impl ViewRepo {
    pub(super) async fn agent() -> Self {
        Self::serve(Native::of(agent_state().await)).await
    }
}
