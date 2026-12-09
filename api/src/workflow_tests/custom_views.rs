use super::native_vcs::Native;
use super::*;
use scope_domain::{
    repo_config::RepoConfigFileRule,
    views::{ViewDefinition, ViewReaders, ViewZones, Views, ZoneId},
};
use std::process::Output;

mod git_fixture;
mod open_views;
mod reads;

pub(super) use git_fixture::{
    AgentCheckout, agent_checkout, contains_commit, git_views_fixture, push_config,
};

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

pub(super) fn view(id: &str) -> ViewId {
    ViewId::parse(id).unwrap()
}

pub(super) fn zone(id: &str) -> ZoneId {
    ZoneId::parse(id).unwrap()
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

pub(super) async fn stored_repo(state: &AppState) -> Repository {
    find_repo(state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap()
}

async fn add_member(state: &AppState) {
    state
        .metadata
        .auth()
        .insert_user_for_tests(test_user(member_id(), "agent-member", MEMBER_EMAIL))
        .await
        .unwrap();
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, |repo| {
            repo.collaboration.members.push(test_repository_member(
                TEST_REPO_ID,
                member_id(),
                member_permissions(false, false),
            ));
        })
        .await
        .unwrap();
}

pub(super) async fn assign_member(state: &AppState, member_view: &str, can_push: bool) {
    let permissions = serde_json::json!({
        "permissions": {
            "can_push": can_push,
            "can_change_file_visibility": false,
            "view": member_view,
        }
    });
    expect_json(
        api_request(
            router(state.clone()),
            "PATCH",
            &format!("/v1/repos/owner/repo/members/{}", member_id()),
            Some(&bearer_header()),
            Some(&permissions.to_string()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
}

pub(super) async fn set_config(state: &AppState, config: RepoConfig) {
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, move |repo| {
            repo.policy = scope_domain::policy::Policy::new(config.files.default.clone());
            repo.repo_config = config;
            repo.bump_content_version();
        })
        .await
        .unwrap();
}

pub(super) fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

pub(super) struct ViewRepo {
    pub(super) native: Native,
    origin: String,
    _server: TestServer,
    root: tempfile::TempDir,
}

pub(super) async fn seeded(config: RepoConfig, files: &[(&str, &str)]) -> AppState {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    set_config(&state, config).await;
    seed_main(&state, "initial", files).await;
    state
}

pub(super) async fn agent_state() -> AppState {
    let config = with_docs(agent_config("Agent", &["public"]), "public");
    let state = seeded(config, &with_guide()).await;
    add_member(&state).await;
    assign_member(&state, "agent", false).await;
    state
}

impl ViewRepo {
    pub(super) async fn serve(state: AppState) -> Self {
        let (origin, server) = spawn_test_server(&state).await;
        Self {
            native: Native {
                app: router(state.clone()),
                state,
            },
            origin,
            _server: server,
            root: tempfile::tempdir().unwrap(),
        }
    }

    pub(super) async fn start(config: RepoConfig, files: &[(&str, &str)]) -> Self {
        Self::serve(seeded(config, files).await).await
    }

    pub(super) async fn agent() -> Self {
        Self::serve(agent_state().await).await
    }

    pub(super) fn state(&self) -> &AppState {
        &self.native.state
    }

    pub(super) fn url(&self, git_view: &str) -> String {
        format!("{}/git/{git_view}/{TEST_REPO_ID}", self.origin)
    }

    pub(super) fn dir(&self, name: &str) -> std::path::PathBuf {
        self.root.path().join(name)
    }

    pub(super) async fn git(&self, dir: &str, bearer: Option<&str>, args: &[&str]) -> Output {
        let mut command = std::process::Command::new("git");
        command
            .current_dir(self.root.path())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", "user.name=View Tester"])
            .args(["-c", "user.email=view-tester@example.com"])
            .args(["-c", "commit.gpgsign=false", "-c", "credential.helper="]);
        if let Some(bearer) = bearer {
            command
                .arg("-c")
                .arg(format!("http.extraHeader=Authorization: {bearer}"));
        }
        if !dir.is_empty() {
            command.arg("-C").arg(self.dir(dir));
        }
        command.args(args);
        tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap()
    }

    pub(super) async fn ok(&self, dir: &str, bearer: Option<&str>, args: &[&str]) -> String {
        let output = self.git(dir, bearer, args).await;
        assert!(output.status.success(), "git {args:?}: {}", text(&output));
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    pub(super) async fn clone(&self, git_view: &str, bearer: Option<&str>, dir: &str) -> Output {
        let url = self.url(git_view);
        self.git("", bearer, &["clone", "--quiet", &url, dir]).await
    }

    pub(super) async fn clone_ok(&self, git_view: &str, bearer: Option<&str>, dir: &str) {
        let cloned = self.clone(git_view, bearer, dir).await;
        assert!(cloned.status.success(), "{}", text(&cloned));
    }

    pub(super) async fn commit(&self, dir: &str, files: &[(&str, &str)], message: &str) -> String {
        for (path, contents) in files {
            let path = self.dir(dir).join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        self.ok(dir, None, &["add", "-A"]).await;
        self.ok(dir, None, &["commit", "--quiet", "-m", message])
            .await;
        self.ok(dir, None, &["rev-parse", "HEAD"]).await
    }

    pub(super) async fn push(
        &self,
        dir: &str,
        bearer: &str,
        git_view: &str,
        refspec: &str,
    ) -> Output {
        let url = self.url(git_view);
        self.git(dir, Some(bearer), &["push", &url, refspec]).await
    }

    pub(super) async fn push_ok(&self, dir: &str, bearer: &str, git_view: &str, refspec: &str) {
        let pushed = self.push(dir, bearer, git_view, refspec).await;
        assert!(pushed.status.success(), "{}", text(&pushed));
    }

    pub(super) async fn pull(&self, dir: &str, bearer: &str) {
        self.ok(dir, Some(bearer), &["pull", "--quiet", "--ff-only"])
            .await;
    }

    pub(super) async fn files(&self, dir: &str) -> Vec<String> {
        self.ok(dir, None, &["ls-files"])
            .await
            .lines()
            .map(str::to_string)
            .collect()
    }

    pub(super) fn read(&self, dir: &str, path: &str) -> Option<String> {
        fs::read_to_string(self.dir(dir).join(path)).ok()
    }

    pub(super) async fn has_object(&self, dir: &str, oid: &str) -> bool {
        self.git(dir, None, &["cat-file", "-e", oid])
            .await
            .status
            .success()
    }

    pub(super) async fn remote_main(&self, git_view: &str, bearer: &str) -> String {
        let url = self.url(git_view);
        let listed = self
            .ok("", Some(bearer), &["ls-remote", &url, "refs/heads/main"])
            .await;
        listed.split_whitespace().next().unwrap().to_string()
    }

    pub(super) async fn native_main(&self, main_view: &str) -> String {
        let zones = stored_repo(self.state())
            .await
            .repo_config
            .views()
            .view_zones(&view(main_view))
            .into_iter()
            .collect::<Vec<_>>();
        self.state()
            .metadata
            .native_vcs()
            .main_oid(TEST_REPO_ID, &zones)
            .await
            .unwrap()
            .unwrap()
    }

    pub(super) async fn frontier(&self) -> BTreeMap<ZoneId, u64> {
        self.native
            .sync("private", &bearer_header(), false)
            .await
            .frontier
    }

    pub(super) async fn status(&self, method: &str, uri: &str, bearer: Option<&str>) -> StatusCode {
        self.native.call(method, uri, bearer, None).await.0
    }

    pub(super) async fn get(&self, uri: &str, bearer: &str) -> serde_json::Value {
        self.native.json_ok("GET", uri, bearer, None).await
    }

    pub(super) async fn change(&self, request_id: &str) -> serde_json::Value {
        let uri = format!("/v1/repos/{TEST_REPO_ID}/requests/{request_id}");
        self.get(&uri, &bearer_header()).await["request"]["change"].clone()
    }

    pub(super) async fn fetch_requests(&self, dir: &str, bearer: &str, git_view: &str) {
        let url = self.url(git_view);
        let refspec = "+refs/requests/*:refs/remotes/scope/*";
        self.ok(dir, Some(bearer), &["fetch", "--quiet", &url, refspec])
            .await;
    }
}
