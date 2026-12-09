use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn custom_views_define_label_assign_and_read_through_git() {
    let repo = ViewRepo::agent().await;
    let member = member_bearer();
    repo.clone_ok("agent", Some(&member), "agent").await;
    assert_eq!(
        repo.files("agent").await,
        ["README.md", "docs/guide.md", "src/lib.rs", "src/main.rs"]
    );
    repo.clone_ok("private", Some(&bearer_header()), "full")
        .await;
    let hidden = [
        repo.ok("full", None, &["rev-parse", "HEAD:secret.md"])
            .await,
        repo.ok("full", None, &["rev-parse", "HEAD:ops/run.sh"])
            .await,
    ];
    for oid in &hidden {
        assert!(!repo.has_object("agent", oid).await, "{oid}");
    }

    let frontier = repo.frontier().await;
    let agent_head = repo.remote_main("agent", &member).await;
    set_config(
        repo.state(),
        with_docs(agent_config("Agents", &["public"]), "public"),
    )
    .await;
    let summary = repo.get("/v1/repos/owner/repo", &member).await;
    assert_eq!(summary["views"][2]["id"], "agent", "{summary}");
    assert_eq!(summary["views"][2]["name"], "Agents", "{summary}");
    assert_eq!(repo.remote_main("agent", &member).await, agent_head);
    assert_eq!(repo.frontier().await, frontier);

    set_config(repo.state(), with_docs(agent_and_ops_config(), "public")).await;
    repo.pull("agent", &member).await;
    assert_eq!(
        repo.ok(
            "agent",
            None,
            &["rev-list", "--count", &format!("{agent_head}..HEAD")],
        )
        .await,
        "1"
    );
    assert_eq!(
        repo.files("agent").await,
        [
            "README.md",
            "docs/guide.md",
            "ops/run.sh",
            "src/lib.rs",
            "src/main.rs"
        ]
    );
    assert_eq!(
        repo.read("agent", "ops/run.sh").as_deref(),
        Some("echo run\n")
    );
    assert!(!repo.has_object("agent", &hidden[0]).await);
    repo.clone_ok("public", None, "public").await;
    assert_eq!(repo.files("public").await, ["README.md", "docs/guide.md"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_on_a_narrower_view_cannot_read_or_push_through_the_full_view() {
    let repo = ViewRepo::agent().await;
    let member = member_bearer();
    let owner = bearer_header();
    let private_request = repo
        .native
        .start_request_id(&owner, "private-fix", "private")
        .await;
    let request_uri = format!("/v1/repos/owner/repo/requests/{private_request}");
    for (uri, expected) in [
        (request_uri.as_str(), StatusCode::NOT_FOUND),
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
        assert_eq!(
            repo.status("GET", uri, Some(&member)).await,
            expected,
            "{uri}"
        );
    }
    for (queue_view, listed) in [("private", true), ("agent", false)] {
        let mut ids = Vec::new();
        for section in ["active", "unclaimed", "set_aside", "done"] {
            let uri =
                format!("/v1/repos/owner/repo/requests/queue?section={section}&view={queue_view}");
            let page = repo.get(&uri, &owner).await;
            ids.extend(
                page["requests"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|item| item["request"]["id"].as_str().unwrap().to_string()),
            );
        }
        assert_eq!(
            ids.contains(&private_request),
            listed,
            "{queue_view}: {ids:?}"
        );
    }
    let files = repo.get("/v1/repos/owner/repo/files", &member).await;
    assert_eq!(
        files
            .as_array()
            .unwrap()
            .iter()
            .map(|file| file["path"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "/README.md",
            "/docs/guide.md",
            "/src/lib.rs",
            "/src/main.rs"
        ]
    );
    for (bearer, uri, expected) in [
        (
            &member,
            "/v1/repos/owner/repo/languages",
            vec![("Rust", 29)],
        ),
        (
            &owner,
            "/v1/repos/owner/repo/languages",
            vec![("Rust", 29), ("Shell", 9)],
        ),
        (
            &owner,
            "/v1/repos/owner/repo/languages?view=agent",
            vec![("Rust", 29)],
        ),
    ] {
        let languages = repo.get(uri, bearer).await;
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
            expected,
            "{uri}"
        );
    }
    let summary = repo.get("/v1/repos/owner/repo", &member).await;
    assert!(
        summary["git_remote_url"]
            .as_str()
            .unwrap()
            .ends_with("/git/agent/owner/repo"),
        "{summary}"
    );
    assert_eq!(summary["views"][2]["id"], "agent");
    let paths = |files: serde_json::Value| {
        files
            .as_array()
            .unwrap()
            .iter()
            .map(|file| file["path"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let full = paths(repo.get("/v1/repos/owner/repo/files", &owner).await);
    let agent = paths(
        repo.get("/v1/repos/owner/repo/files?view=agent", &owner)
            .await,
    );
    assert_eq!(
        full.iter()
            .filter(|path| !agent.contains(path))
            .collect::<Vec<_>>(),
        ["/ops/run.sh", "/secret.md"]
    );
    for preview_view in ["agent", "private"] {
        let uri = format!("/v1/repos/owner/repo/projection-preview?view={preview_view}");
        let (status, body) = repo.native.json("GET", &uri, &member, None).await;
        match preview_view {
            "agent" => {
                assert_eq!(status, StatusCode::OK, "{body}");
                assert_eq!(body["summary"]["hidden_files"], 0, "{body}");
                assert!(!body.to_string().contains("secret"), "{body}");
            }
            _ => assert_eq!(status, StatusCode::FORBIDDEN, "{body}"),
        }
    }

    let private_url = repo.url("private");
    let private_read = repo
        .git("", Some(&member), &["ls-remote", &private_url])
        .await;
    assert!(!private_read.status.success(), "{}", text(&private_read));
    for (git_view, expected) in [
        ("private", StatusCode::NOT_FOUND),
        ("agent", StatusCode::FORBIDDEN),
    ] {
        let uri = format!("/git/{git_view}/owner/repo/info/refs?service=git-receive-pack");
        assert_eq!(
            repo.status("GET", &uri, Some(&member)).await,
            expected,
            "{git_view}"
        );
    }
    let frontier = repo.frontier().await;
    repo.clone_ok("agent", Some(&member), "agent").await;
    repo.commit(
        "agent",
        &[("src/main.rs", "fn main() { push() }\n")],
        "push",
    )
    .await;
    for git_view in ["agent", "private"] {
        let pushed = repo
            .push("agent", &member, git_view, "HEAD:refs/heads/main")
            .await;
        assert!(!pushed.status.success(), "{git_view}: {}", text(&pushed));
    }
    assert_eq!(repo.frontier().await, frontier);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn github_run_output_needs_the_full_view() {
    let repo = ViewRepo::agent().await;
    let listed = [
        "/v1/repos/owner/repo/github",
        "/v1/repos/owner/repo/github/workflow-runs",
    ];
    for uri in listed {
        assert_eq!(
            repo.status("GET", uri, Some(&bearer_header())).await,
            StatusCode::OK,
            "owner {uri}"
        );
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
        let (status, _) = repo
            .native
            .call(
                method,
                uri,
                Some(&member_bearer()),
                body.map(str::to_string),
            )
            .await;
        assert!(
            matches!(status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND),
            "{method} {uri}: {status}"
        );
    }
}
