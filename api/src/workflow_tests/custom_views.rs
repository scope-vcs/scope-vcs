use super::*;
use scope_domain::{
    repo_config::RepoConfigFileRule,
    requests::{RequestActorRole, StartRequestInput},
    views::{ViewDefinition, ViewReaders, ViewZones, Views, ZoneId},
};

pub(super) const MEMBER_SUBJECT: &str = "user_agent_member";
const MEMBER_EMAIL: &str = "agent-member@example.com";
const FILES: &[(&str, &str)] = &[
    ("README.md", "readme\n"),
    ("src/main.rs", "fn main() {}\n"),
    ("src/lib.rs", "pub fn lib() {}\n"),
    ("secret.md", "owner only\n"),
    ("ops/run.sh", "echo run\n"),
];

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

pub(super) async fn stored_repo(state: &AppState) -> Repository {
    find_repo(state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap()
}

pub(super) async fn push_config(state: &AppState, head_oid: &str, config: &RepoConfig) -> Response {
    let base = repo_config_fingerprint(&stored_repo(state).await.repo_config).unwrap();
    api_request(
        router(state.clone()),
        "POST",
        "/v1/repos/owner/repo/push-intents",
        Some(&bearer_header()),
        Some(&push_intent_request_json_with_base(
            head_oid,
            base,
            config.clone(),
        )),
    )
    .await
}

async fn member_request(state: &AppState, method: &str, uri: &str) -> StatusCode {
    api_request(
        router(state.clone()),
        method,
        uri,
        Some(&member_bearer()),
        None,
    )
    .await
    .status()
}

async fn publish_files(state: &AppState, label: &str, config: RepoConfig) -> (String, TempGitRepo) {
    publish(state, label, FILES, config).await
}

async fn publish(
    state: &AppState,
    label: &str,
    files: &[(&str, &str)],
    config: RepoConfig,
) -> (String, TempGitRepo) {
    let source = temp_git_repo(label);
    for (path, content) in files {
        let path = source.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    run_git(Some(&source), &["add", "-A"], "add custom view files").unwrap();
    commit_all(&source, "initial");
    let bare = clone_test_repo(&source, &format!("{label}-bare"), true);
    let head = git_head_oid(&bare);
    apply_first_push_from_staging_repo(state, &bare, config).await;
    (head, source)
}

pub(super) async fn fixture(label: &str) -> (AppState, String, TempGitRepo) {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let (head, source) = publish_files(&state, label, config_with(Vec::new(), &[])).await;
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

    expect_json(
        push_config(&state, &head, &agent_config("Agent", &["public"])).await,
        StatusCode::OK,
    )
    .await;
    let assigned = api_request(
        router(state.clone()),
        "PATCH",
        &format!("/v1/repos/owner/repo/members/{}", member_id()),
        Some(&bearer_header()),
        Some(r#"{"permissions":{"can_push":false,"can_change_file_visibility":false,"view":"agent"}}"#),
    )
    .await;
    expect_json(assigned, StatusCode::OK).await;
    (state, head, source)
}

pub(super) fn git_with_member(
    repo: Option<&FsPath>,
    remote: &str,
    args: &[&str],
    action: &str,
) -> String {
    git_as(&member_bearer(), repo, remote, args, action)
}

fn git_as(
    bearer: &str,
    repo: Option<&FsPath>,
    remote: &str,
    args: &[&str],
    action: &str,
) -> String {
    let header = format!("http.{remote}.extraHeader=Authorization: {bearer}");
    let mut command = vec!["-c", header.as_str()];
    command.extend_from_slice(args);
    let output = run_git_output(repo, &command, action).unwrap();
    assert!(
        output.status.success(),
        "{action}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn tracked_files(checkout: &FsPath) -> Vec<String> {
    git_stdout_text(checkout, &["ls-files"], "list tracked files")
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

fn remote_main(remote: &str) -> String {
    git_with_member(
        None,
        remote,
        &["ls-remote", remote, "refs/heads/main"],
        "read remote main",
    )
    .split_whitespace()
    .next()
    .unwrap()
    .to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn custom_views_define_label_assign_and_read_through_git() {
    let (state, head, source) = fixture("custom-views-acceptance").await;
    let (origin, _server) = spawn_test_server(&state).await;
    let agent_remote = format!("{origin}/git/agent/{TEST_REPO_ID}");
    let checkout = TempGitRepo(unique_test_path("custom-views-agent-clone"));
    git_with_member(
        None,
        &agent_remote,
        &["clone", &agent_remote, checkout.to_str().unwrap()],
        "clone agent view",
    );
    assert_eq!(
        tracked_files(&checkout),
        ["README.md", "src/lib.rs", "src/main.rs"]
    );
    let secret_oid = git_stdout_text(&source, &["rev-parse", "HEAD:secret.md"], "secret oid")
        .unwrap()
        .trim()
        .to_string();
    assert!(
        !run_git_output(
            Some(&checkout),
            &["cat-file", "-e", &secret_oid],
            "probe private object"
        )
        .unwrap()
        .status
        .success()
    );

    let sets_before = stored_repo(&state).await.visibility_change_sets;
    let agent_head = remote_main(&agent_remote);
    expect_json(
        push_config(&state, &head, &agent_config("Agents", &["public"])).await,
        StatusCode::OK,
    )
    .await;
    let renamed = stored_repo(&state).await;
    assert_eq!(renamed.visibility_change_sets, sets_before);
    assert_eq!(
        renamed.repo_config.views().display_name(&view("agent")),
        "Agents"
    );
    assert_eq!(remote_main(&agent_remote), agent_head);

    expect_json(
        push_config(&state, &head, &agent_and_ops_config()).await,
        StatusCode::OK,
    )
    .await;
    git_with_member(
        Some(&checkout),
        &agent_remote,
        &["pull", "--ff-only", &agent_remote, "main"],
        "fast-forward agent clone",
    );
    assert_eq!(
        git_stdout_text(
            &checkout,
            &["rev-list", "--count", &format!("{agent_head}..HEAD")],
            "count appended projected commits",
        )
        .unwrap()
        .trim(),
        "1"
    );
    assert_eq!(
        tracked_files(&checkout),
        ["README.md", "ops/run.sh", "src/lib.rs", "src/main.rs"]
    );

    let without_agent = config_with(vec![custom_view("ops", "Ops", &[])], &[("/ops/**", "ops")]);
    assert_eq!(
        push_config(&state, &head, &without_agent).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        push_config(&state, &head, &agent_config("Agent", &["public"]))
            .await
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        stored_repo(&state).await.repo_config,
        agent_and_ops_config()
    );

    let mut crowded = serde_json::to_value(agent_and_ops_config()).unwrap();
    let defined = crowded["views"].as_array().unwrap().len();
    for index in defined..=Views::MAX_VIEWS {
        crowded["views"].as_array_mut().unwrap().push(
            serde_json::to_value(view_reading(
                &format!("team{index}"),
                &format!("Team {index}"),
                &["public"],
            ))
            .unwrap(),
        );
    }
    assert_eq!(
        crowded["views"].as_array().unwrap().len(),
        Views::MAX_VIEWS + 1
    );
    let refused = api_request(
        router(state.clone()),
        "POST",
        "/v1/repos/owner/repo/push-intents",
        Some(&bearer_header()),
        Some(
            &serde_json::json!({
                "head_oid": head,
                "base_config_hash": repo_config_fingerprint(&agent_and_ops_config()).unwrap(),
                "config": crowded,
                "view": "private",
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        stored_repo(&state).await.repo_config,
        agent_and_ops_config()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_on_a_narrower_view_cannot_read_or_push_through_the_full_view() {
    let (state, head, _source) = fixture("custom-views-narrow-member").await;
    state
        .metadata
        .requests()
        .start_request(StartRequestInput {
            base: scope_domain::requests::RequestBase::Main {
                review_base_oid: (head.clone()).clone(),
            },
            id: "req_private_views".to_string(),
            repo_id: TEST_REPO_ID.to_string(),
            name: "private-fix".to_string(),
            author_user_id: test_owner_id(),
            title: None,
            author_role: RequestActorRole::Owner,
            author_view: view("private"),
            view: view("private"),
            main_ancestor_oid: head.clone(),
            event_id: "event_req_private_views_started".to_string(),
            now_unix: 2,
        })
        .await
        .unwrap();

    for (uri, expected) in [
        (
            "/v1/repos/owner/repo/requests/req_private_views",
            StatusCode::NOT_FOUND,
        ),
        ("/v1/repos/owner/repo/config", StatusCode::FORBIDDEN),
        (
            "/v1/repos/owner/repo/history?view=private",
            StatusCode::FORBIDDEN,
        ),
        (
            "/v1/repos/owner/repo/files?view=private",
            StatusCode::FORBIDDEN,
        ),
        (
            "/v1/repos/owner/repo/languages?view=private",
            StatusCode::FORBIDDEN,
        ),
        ("/v1/repos/owner/repo/history", StatusCode::OK),
        (
            "/v1/repos/owner/repo/requests/queue?section=active&view=private",
            StatusCode::FORBIDDEN,
        ),
    ] {
        assert_eq!(member_request(&state, "GET", uri).await, expected, "{uri}");
    }
    for (queue_view, listed) in [("private", true), ("agent", false)] {
        let mut ids = Vec::new();
        for section in ["active", "unclaimed", "set_aside", "done"] {
            let page = response_json(
                api_request(
                    router(state.clone()),
                    "GET",
                    &format!(
                        "/v1/repos/owner/repo/requests/queue?section={section}&view={queue_view}"
                    ),
                    Some(&bearer_header()),
                    None,
                )
                .await,
            )
            .await;
            ids.extend(
                page["requests"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|item| item["request"]["id"].as_str().unwrap().to_string()),
            );
        }
        assert_eq!(
            ids.iter().any(|id| id == "req_private_views"),
            listed,
            "{queue_view}: {ids:?}"
        );
    }
    let files = response_json(
        api_request(
            router(state.clone()),
            "GET",
            "/v1/repos/owner/repo/files",
            Some(&member_bearer()),
            None,
        )
        .await,
    )
    .await;
    assert_eq!(
        files
            .as_array()
            .unwrap()
            .iter()
            .map(|file| file["path"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["/README.md", "/src/lib.rs", "/src/main.rs"]
    );
    for (bearer, uri, expected) in [
        (
            member_bearer(),
            "/v1/repos/owner/repo/languages",
            vec![("Rust", 29)],
        ),
        (
            bearer_header(),
            "/v1/repos/owner/repo/languages",
            vec![("Rust", 29), ("Shell", 9)],
        ),
        (
            bearer_header(),
            "/v1/repos/owner/repo/languages?view=agent",
            vec![("Rust", 29)],
        ),
    ] {
        let languages = response_json(
            api_request(router(state.clone()), "GET", uri, Some(&bearer), None).await,
        )
        .await;
        assert_eq!(
            languages
                .as_array()
                .unwrap()
                .iter()
                .map(|language| (
                    language["name"].as_str().unwrap(),
                    language["bytes"].as_u64().unwrap()
                ))
                .collect::<Vec<_>>(),
            expected
        );
    }
    let summary = response_json(
        api_request(
            router(state.clone()),
            "GET",
            "/v1/repos/owner/repo",
            Some(&member_bearer()),
            None,
        )
        .await,
    )
    .await;
    assert!(
        summary["git_remote_url"]
            .as_str()
            .unwrap()
            .ends_with("/git/agent/owner/repo"),
        "{summary}"
    );
    assert_eq!(summary["views"][2]["id"], "agent");

    for (bearer, sees_hidden_files) in [(member_bearer(), false), (bearer_header(), true)] {
        let preview = response_json(
            api_request(
                router(state.clone()),
                "GET",
                "/v1/repos/owner/repo/projection-preview?view=agent",
                Some(&bearer),
                None,
            )
            .await,
        )
        .await;
        let hidden = preview["summary"]["hidden_files"].as_u64().unwrap();
        assert_eq!(hidden > 0, sees_hidden_files, "{preview}");
    }

    let (origin, _server) = spawn_test_server(&state).await;
    let private_remote = format!("{origin}/git/private/{TEST_REPO_ID}");
    let header = format!(
        "http.{private_remote}.extraHeader=Authorization: {}",
        member_bearer()
    );
    let private_read = run_git_output(
        None,
        &["-c", &header, "ls-remote", &private_remote],
        "read private view as narrower member",
    )
    .unwrap();
    assert!(!private_read.status.success());
    for (git_view, expected) in [
        ("private", StatusCode::NOT_FOUND),
        ("agent", StatusCode::NOT_FOUND),
    ] {
        assert_eq!(
            member_request(
                &state,
                "GET",
                &format!("/git/{git_view}/owner/repo/info/refs?service=git-receive-pack"),
            )
            .await,
            expected,
            "{git_view}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn github_run_output_needs_the_full_view() {
    let (state, _head, _source) = fixture("custom-views-run-gates").await;
    let listed = [
        "/v1/repos/owner/repo/github",
        "/v1/repos/owner/repo/github/workflow-runs",
    ];
    for uri in listed {
        let owner = api_request(
            router(state.clone()),
            "GET",
            uri,
            Some(&bearer_header()),
            None,
        )
        .await
        .status();
        assert_eq!(owner, StatusCode::OK, "owner {uri}");
    }
    let refused = listed.iter().map(|uri| ("GET", *uri, None)).chain([
        ("GET", "/v1/repos/owner/repo/dependencies/closure", None),
        ("GET", "/v1/repos/owner/repo/github/workflow-runs/1", None),
        (
            "GET",
            "/v1/repos/owner/repo/github/workflow-runs/1/jobs/1/log",
            None,
        ),
        ("POST", "/v1/repos/owner/repo/github/run-import", None),
        (
            "PUT",
            "/v1/repos/owner/repo/github/run-import",
            Some(r#"{"count":5}"#),
        ),
        (
            "PUT",
            "/v1/repos/owner/repo/github/required-checks",
            Some(r#"{"names":["build"]}"#),
        ),
    ]);
    for (method, uri, body) in refused {
        let status = api_request(
            router(state.clone()),
            method,
            uri,
            Some(&member_bearer()),
            body,
        )
        .await
        .status();
        assert!(
            matches!(status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND),
            "{method} {uri}: {status}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_full_and_open_views_work_under_any_ids() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let mut maintainer = custom_view("maintainer", "Maintainers", &[]);
    maintainer.zones = ViewZones::All;
    let mut community = custom_view("community", "Community", &[]);
    community.readers = ViewReaders::Anyone;
    let mut config = repo_config(zone("maintainer"));
    config.views = Views::new(
        vec![zone("maintainer"), zone("community")],
        vec![maintainer, community],
    )
    .unwrap();
    config.files.rules = vec![RepoConfigFileRule {
        path: "/README.md".to_string(),
        zone: zone("community"),
    }];
    let seeded = config.clone();
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, |repo| {
            repo.repo_config = seeded;
            repo.policy = scope_domain::policy::Policy::new(zone("maintainer"));
            repo.bump_content_version();
        })
        .await
        .unwrap();
    let (head, _source) = publish_files(&state, "arbitrary-view-ids", config).await;

    let summary = response_json(
        api_request(
            router(state.clone()),
            "GET",
            "/v1/repos/owner/repo",
            None,
            None,
        )
        .await,
    )
    .await;
    assert_eq!(summary["access"]["view"], "community");

    let (origin, _server) = spawn_test_server(&state).await;
    let community_remote = format!("{origin}/git/community/{TEST_REPO_ID}");
    let checkout = TempGitRepo(unique_test_path("arbitrary-view-ids-community"));
    run_git(
        None,
        &["clone", &community_remote, checkout.to_str().unwrap()],
        "anonymously clone the open view",
    )
    .unwrap();
    assert_eq!(tracked_files(&checkout), ["README.md"]);
    let community_main = git_head_oid(&checkout);
    assert!(
        !run_git_output(
            None,
            &[
                "ls-remote",
                &format!("{origin}/git/maintainer/{TEST_REPO_ID}"),
            ],
            "anonymously probe the full view",
        )
        .unwrap()
        .status
        .success()
    );

    for (id, request_view, main, request_head) in [
        ("req_community", "community", &community_main, "c"),
        ("req_maintainer", "maintainer", &head, "d"),
    ] {
        state
            .metadata
            .requests()
            .start_request(StartRequestInput {
                base: scope_domain::requests::RequestBase::Main {
                    review_base_oid: main.clone(),
                },
                id: id.to_string(),
                repo_id: TEST_REPO_ID.to_string(),
                name: id.replace('_', "-"),
                author_user_id: test_owner_id(),
                title: Some(format!("Shared fix in {request_view}")),
                author_role: RequestActorRole::Owner,
                author_view: view("maintainer"),
                view: view(request_view),
                main_ancestor_oid: main.clone(),
                event_id: format!("event_{id}_started"),
                now_unix: 2,
            })
            .await
            .unwrap();
        state
            .metadata
            .requests()
            .record_working_request_upload(
                scope_domain::requests::RecordWorkingRequestUploadInput {
                    request_id: id.to_string(),
                    actor_user_id: test_owner_id(),
                    expected_old_head_oid: None,
                    new_head_oid: request_head.repeat(40),
                    now_unix: 3,
                },
            )
            .await
            .unwrap();
        let submitted = api_request(
            router(state.clone()),
            "POST",
            &format!("/v1/repos/owner/repo/requests/{id}/submit"),
            Some(&bearer_header()),
            Some("{}"),
        )
        .await;
        assert_eq!(submitted.status(), StatusCode::OK, "{id}");
    }
    let mut anonymous = Vec::new();
    for section in ["active", "unclaimed", "set_aside", "done"] {
        let page = response_json(
            api_request(
                router(state.clone()),
                "GET",
                &format!(
                    "/v1/repos/owner/repo/requests/queue?section={section}&search=shared%20fix"
                ),
                None,
                None,
            )
            .await,
        )
        .await;
        anonymous.extend(
            page["requests"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| entry["request"]["id"].as_str().unwrap().to_string()),
        );
    }
    assert_eq!(anonymous, ["req_community"]);
}

struct ZoneAgent {
    subject: &'static str,
    email: &'static str,
    view: &'static str,
}

impl ZoneAgent {
    fn id(&self) -> String {
        scope_postgres::db::scope_user_id_for_auth_identity("clerk", self.subject)
    }

    fn bearer(&self) -> String {
        bearer_header_for(self.subject, self.email)
    }

    fn git(&self, origin: &str, repo: Option<&FsPath>, args: &[&str], action: &str) -> String {
        let remote = format!("{origin}/git/{}/{TEST_REPO_ID}", self.view);
        let args = args
            .iter()
            .map(|arg| {
                if *arg == "REMOTE" {
                    remote.as_str()
                } else {
                    arg
                }
            })
            .collect::<Vec<_>>();
        git_as(&self.bearer(), repo, &remote, &args, action)
    }

    fn clone(&self, origin: &str, label: &str) -> TempGitRepo {
        let checkout = TempGitRepo(unique_test_path(label));
        self.git(
            origin,
            None,
            &["clone", "REMOTE", checkout.to_str().unwrap()],
            "clone through the agent view",
        );
        checkout
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlapping_agent_views_share_zones_without_sharing_requests() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let frontend = ZoneAgent {
        subject: "user_frontend_agent",
        email: "frontend-agent@example.com",
        view: "frontend-agent",
    };
    let backend = ZoneAgent {
        subject: "user_backend_agent",
        email: "backend-agent@example.com",
        view: "backend-agent",
    };
    let config = zoned_config(
        &["web", "shared", "ui-kit", "api"],
        vec![
            view_reading("frontend-agent", "Frontend", &["web", "shared", "ui-kit"]),
            view_reading("backend-agent", "Backend", &["api", "shared"]),
        ],
        &[
            ("/web/**", "web"),
            ("/shared/**", "shared"),
            ("/ui-kit/**", "ui-kit"),
            ("/api/**", "api"),
        ],
    );
    publish(
        &state,
        "zones-monorepo",
        &[
            ("README.md", "readme\n"),
            ("web/app.ts", "app\n"),
            ("shared/types.ts", "export type Id = string\n"),
            ("ui-kit/button.tsx", "button\n"),
            ("api/server.rs", "fn main() {}\n"),
            ("secret.md", "owner only\n"),
        ],
        config,
    )
    .await;
    for agent in [&frontend, &backend] {
        state
            .metadata
            .auth()
            .insert_user_for_tests(test_user(agent.id(), agent.view, agent.email))
            .await
            .unwrap();
    }
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, |repo| {
            for agent in [&frontend, &backend] {
                let mut permissions = member_permissions(false, false);
                permissions.view = view(agent.view);
                repo.collaboration.members.push(test_repository_member(
                    TEST_REPO_ID,
                    agent.id(),
                    permissions,
                ));
            }
        })
        .await
        .unwrap();

    let (origin, _server) = spawn_test_server(&state).await;
    let frontend_checkout = frontend.clone(&origin, "zones-frontend-clone");
    let backend_checkout = backend.clone(&origin, "zones-backend-clone");
    assert_eq!(
        tracked_files(&frontend_checkout),
        ["shared/types.ts", "ui-kit/button.tsx", "web/app.ts"]
    );
    assert_eq!(
        tracked_files(&backend_checkout),
        ["api/server.rs", "shared/types.ts"]
    );

    let started = expect_json(
        api_request(
            router(state.clone()),
            "POST",
            &format!("/v1/repos/{TEST_REPO_ID}/requests"),
            Some(&frontend.bearer()),
            Some(&serde_json::json!({ "name": "shared-id", "view": frontend.view }).to_string()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let request_id = started["request"]["id"].as_str().unwrap().to_string();
    fs::write(
        frontend_checkout.join("shared/types.ts"),
        "export type Id = number\n",
    )
    .unwrap();
    run_git(
        Some(&frontend_checkout),
        &["add", "-A"],
        "stage the shared change",
    )
    .unwrap();
    commit_all(&frontend_checkout, "share numeric ids");
    frontend.git(
        &origin,
        Some(&frontend_checkout),
        &["push", "REMOTE", "HEAD:refs/heads/shared-id"],
        "push the shared change",
    );
    submit_request(router(state.clone()), &request_id, &frontend.bearer()).await;

    let request_uri = format!("/v1/repos/{TEST_REPO_ID}/requests/{request_id}");
    let read_as = |bearer: String| {
        let state = state.clone();
        let uri = request_uri.clone();
        async move {
            api_request(router(state), "GET", &uri, Some(&bearer), None)
                .await
                .status()
        }
    };
    assert_eq!(read_as(backend.bearer()).await, StatusCode::NOT_FOUND);
    assert_eq!(read_as(bearer_header()).await, StatusCode::OK);

    let merged = expect_json(
        api_request(
            router(state.clone()),
            "POST",
            &format!("{request_uri}/merge"),
            Some(&bearer_header()),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(merged["request"]["state"], "Merged");
    backend.git(
        &origin,
        Some(&backend_checkout),
        &["pull", "--ff-only", "REMOTE", "main"],
        "pull the merged shared change",
    );
    assert_eq!(
        fs::read_to_string(backend_checkout.join("shared/types.ts")).unwrap(),
        "export type Id = number\n"
    );
    assert_eq!(
        tracked_files(&backend_checkout),
        ["api/server.rs", "shared/types.ts"]
    );
}
