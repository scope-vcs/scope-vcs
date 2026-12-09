use super::*;
use serde_json::json;

async fn anonymous_json(repo: &ViewRepo, uri: &str) -> serde_json::Value {
    let (status, body) = repo.native.call("GET", uri, None, None).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    serde_json::from_slice(&body).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_full_and_open_views_work_under_any_ids() {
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
    let repo = ViewRepo::start(with_docs(config, "community"), &with_guide()).await;
    let owner = bearer_header();

    let summary = anonymous_json(&repo, "/v1/repos/owner/repo").await;
    assert_eq!(summary["access"]["view"], "community", "{summary}");
    repo.clone_ok("community", None, "community").await;
    assert_eq!(
        repo.files("community").await,
        ["README.md", "docs/guide.md"]
    );
    let maintainer_url = repo.url("maintainer");
    let probed = repo.git("", None, &["ls-remote", &maintainer_url]).await;
    assert!(!probed.status.success(), "{}", text(&probed));

    let mut started = Vec::new();
    for (request_view, path, content) in [
        ("community", "/docs/guide.md", b"shared guide\n".as_slice()),
        ("maintainer", "/secret.md", b"shared secret\n".as_slice()),
    ] {
        let body = json!({
            "name": format!("req-{request_view}"),
            "view": request_view,
            "title": format!("Shared fix in {request_view}"),
        });
        let id = repo.native.start_with(&owner, body).await;
        repo.native
            .revise_files((request_view, &owner), &id, &[(path, content)])
            .await;
        repo.native.submit(&owner, &id).await;
        started.push(id);
    }
    let mut anonymous = Vec::new();
    for section in ["active", "unclaimed", "set_aside", "done"] {
        let uri =
            format!("/v1/repos/owner/repo/requests/queue?section={section}&search=shared%20fix");
        let page = anonymous_json(&repo, &uri).await;
        anonymous.extend(
            page["requests"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| entry["request"]["id"].as_str().unwrap().to_string()),
        );
    }
    assert_eq!(anonymous, [started[0].clone()]);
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
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn overlapping_agent_views_share_zones_without_sharing_requests() {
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
    let repo = ViewRepo::start(
        config,
        &[
            ("/README.md", "readme\n"),
            ("/web/app.ts", "app\n"),
            ("/shared/types.ts", "export type Id = string\n"),
            ("/ui-kit/button.tsx", "button\n"),
            ("/api/server.rs", "fn main() {}\n"),
            ("/secret.md", "owner only\n"),
        ],
    )
    .await;
    for agent in [&frontend, &backend] {
        repo.state()
            .metadata
            .auth()
            .insert_user_for_tests(test_user(agent.id(), agent.view, agent.email))
            .await
            .unwrap();
    }
    repo.state()
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, |stored| {
            for agent in [&frontend, &backend] {
                let mut permissions = member_permissions(false, false);
                permissions.view = view(agent.view);
                stored.collaboration.members.push(test_repository_member(
                    TEST_REPO_ID,
                    agent.id(),
                    permissions,
                ));
            }
        })
        .await
        .unwrap();

    repo.clone_ok(frontend.view, Some(&frontend.bearer()), "frontend")
        .await;
    repo.clone_ok(backend.view, Some(&backend.bearer()), "backend")
        .await;
    assert_eq!(
        repo.files("frontend").await,
        ["shared/types.ts", "ui-kit/button.tsx", "web/app.ts"]
    );
    assert_eq!(
        repo.files("backend").await,
        ["api/server.rs", "shared/types.ts"]
    );

    let request_id = repo
        .native
        .start_request_id(&frontend.bearer(), "shared-id", frontend.view)
        .await;
    repo.commit(
        "frontend",
        &[("shared/types.ts", "export type Id = number\n")],
        "share numeric ids",
    )
    .await;
    repo.push_ok(
        "frontend",
        &frontend.bearer(),
        frontend.view,
        "HEAD:refs/requests/shared-id",
    )
    .await;
    repo.native.submit(&frontend.bearer(), &request_id).await;

    let request_uri = format!("/v1/repos/{TEST_REPO_ID}/requests/{request_id}");
    assert_eq!(
        repo.status("GET", &request_uri, Some(&backend.bearer()))
            .await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        repo.status("GET", &request_uri, Some(&bearer_header()))
            .await,
        StatusCode::OK
    );
    let backend_refs = repo
        .ok(
            "",
            Some(&backend.bearer()),
            &["ls-remote", &repo.url(backend.view), "refs/requests/*"],
        )
        .await;
    assert!(backend_refs.is_empty(), "{backend_refs}");

    let (status, merged) = repo.native.merge_request(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(merged["request"]["state"], "Merged");
    repo.pull("backend", &backend.bearer()).await;
    assert_eq!(
        repo.read("backend", "shared/types.ts").as_deref(),
        Some("export type Id = number\n")
    );
    assert_eq!(
        repo.files("backend").await,
        ["api/server.rs", "shared/types.ts"]
    );
}
