use super::*;

const REQUEST_NAME: &str = "dependency-diff-request";

async fn request_fixture(label: &str) -> (AppState, TempGitRepo) {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let source = temp_git_repo(label);
    for (path, content) in [
        (
            "src/main.ts",
            "import { shown } from './a';\nconsole.log(shown);\n",
        ),
        (
            "src/a.ts",
            "import { value } from './b';\nexport const shown = value;\n",
        ),
        (
            "src/b.ts",
            "import { secret } from '../internal/c';\nexport const value = secret;\n",
        ),
        ("internal/c.ts", "export const secret = 42;\n"),
    ] {
        let path = source.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    run_git(
        Some(&source),
        &["add", "-A"],
        "stage dependency diff fixture",
    )
    .unwrap();
    commit_all(&source, "add dependency diff fixture");
    let bare = clone_test_repo(&source, &format!("{label}-bare"), true);
    let mut config = repo_config(ZoneId::parse("public").unwrap());
    config.files.rules.push(RepoConfigFileRule {
        path: "/internal/**".to_string(),
        zone: ZoneId::parse("private").unwrap(),
    });
    apply_first_push_from_staging_repo(&state, &bare, config).await;
    (state, source)
}

async fn push_leaking_revision(state: &AppState, source: &FsPath) -> String {
    let (origin, _server) = spawn_test_server(state).await;
    let remote = format!("{origin}/git/private/{TEST_REPO_ID}");
    configure_bearer_header(source, &remote, &bearer_header());
    run_git(
        Some(source),
        &["checkout", "-b", REQUEST_NAME],
        "branch the request",
    )
    .unwrap();
    commit_file(
        source,
        "src/leak.ts",
        "import { secret } from '../internal/c';\nexport const leaked = secret;\n",
    );
    commit_file(
        source,
        "src/a.ts",
        "import { leaked } from './leak';\nexport const shown = leaked;\n",
    );
    run_git(
        Some(source),
        &["push", &remote, &format!("HEAD:refs/heads/{REQUEST_NAME}")],
        "push the request revision",
    )
    .unwrap();
    git_head_oid(source)
}

async fn read_request_diff(
    state: &AppState,
    request_id: &str,
    authorization: Option<&str>,
) -> Response {
    api_request(
        router(state.clone()),
        "GET",
        &format!("/v1/repos/owner/repo/requests/{request_id}/dependencies"),
        authorization,
        None,
    )
    .await
}

fn edge_pairs(edges: &serde_json::Value) -> Vec<(String, String)> {
    edges
        .as_array()
        .unwrap()
        .iter()
        .map(|edge| {
            (
                edge["source_key"].as_str().unwrap().to_string(),
                edge["target_key"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn finding_pairs(findings: &serde_json::Value) -> Vec<(String, String)> {
    findings
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| {
            (
                finding["source_path"].as_str().unwrap().to_string(),
                finding["target_path"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn request_dependency_diff_reports_added_edges_and_new_crossings() {
    let (state, source) = request_fixture("dependency-request-diff").await;
    let base_oid = git_head_oid(&source);
    let request_id =
        crate::workflow_tests::requests::start_private_request(&state, REQUEST_NAME, None).await;
    let owner = bearer_header();
    let before_push = expect_json(
        read_request_diff(&state, &request_id, Some(&owner)).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(before_push["status"], "Pending", "{before_push}");
    assert_eq!(before_push["diff"], serde_json::Value::Null);

    let head_oid = push_leaking_revision(&state, &source).await;
    let ready = expect_json(
        read_request_diff(&state, &request_id, Some(&owner)).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(ready["status"], "Ready", "{ready}");
    assert_eq!(ready["error"], serde_json::Value::Null);
    let diff = &ready["diff"];
    assert_eq!(diff["base_commit_oid"], base_oid);
    assert_eq!(diff["head_commit_oid"], head_oid);
    assert_eq!(
        edge_pairs(&diff["added_edges"]),
        [
            ("src/a.ts".into(), "src/leak.ts".into()),
            ("src/leak.ts".into(), "internal/c.ts".into()),
        ]
    );
    assert_eq!(
        edge_pairs(&diff["removed_edges"]),
        [("src/a.ts".into(), "src/b.ts".into())]
    );
    assert_eq!(diff["added_edge_count"], 2);
    assert_eq!(diff["removed_edge_count"], 1);
    assert_eq!(
        finding_pairs(&diff["new_crossings"]),
        [("src/leak.ts".into(), "internal/c.ts".into())]
    );
    assert_eq!(diff["new_crossings"][0]["severity"], "Anyone");
    assert_eq!(finding_pairs(&diff["resolved_crossings"]), []);
    assert_eq!(
        diff["newly_unreferenced_files"],
        serde_json::json!(["src/b.ts"])
    );

    let outsider = bearer_header_for("dependency_outsider", "dependency-outsider@example.com");
    let response = read_request_diff(&state, &request_id, Some(&outsider)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(
        !response_json(response)
            .await
            .to_string()
            .contains("internal/c.ts")
    );
    assert_eq!(
        read_request_diff(&state, "req_missing", Some(&owner))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        read_request_diff(&state, &request_id, None).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn request_dependency_diff_reuses_the_cached_main_graph_for_its_base() {
    let (state, source) = request_fixture("dependency-request-diff-cache").await;
    let main_oid = complete_analysis(&state, reader_output()).await;
    assert_eq!(main_oid, git_head_oid(&source));
    let request_id =
        crate::workflow_tests::requests::start_private_request(&state, REQUEST_NAME, None).await;
    push_leaking_revision(&state, &source).await;
    let ready = expect_json(
        read_request_diff(&state, &request_id, Some(&bearer_header())).await,
        StatusCode::OK,
    )
    .await;
    let diff = &ready["diff"];
    assert_eq!(diff["base_commit_oid"], main_oid);
    assert_eq!(
        edge_pairs(&diff["added_edges"]),
        [
            ("src/a.ts".into(), "src/leak.ts".into()),
            ("src/leak.ts".into(), "internal/c.ts".into()),
            ("src/main.ts".into(), "src/a.ts".into()),
        ]
    );
    assert_eq!(edge_pairs(&diff["removed_edges"]), []);
}

async fn start_public_view_request(state: &AppState) -> String {
    let started = expect_json(
        api_request(
            router(state.clone()),
            "POST",
            &format!("/v1/repos/{TEST_REPO_ID}/requests"),
            Some(&bearer_header()),
            Some(&serde_json::json!({ "name": REQUEST_NAME, "view": "public" }).to_string()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(started["request"]["view"], "public", "{started}");
    started["request"]["id"].as_str().unwrap().to_string()
}

async fn push_public_view_import_of_hidden_file(state: &AppState, label: &str) -> String {
    let (origin, _server) = spawn_test_server(state).await;
    let public = TempGitRepo(unique_test_path(label));
    run_git(
        None,
        &[
            "clone",
            &format!("{origin}/git/public/{TEST_REPO_ID}"),
            public.to_str().unwrap(),
        ],
        "clone the public view",
    )
    .unwrap();
    assert!(!public.join("internal/c.ts").exists());
    let remote = format!("{origin}/git/private/{TEST_REPO_ID}");
    configure_bearer_header(&public, &remote, &bearer_header());
    commit_file(
        &public,
        "src/a.ts",
        "import { secret } from '../internal/c';\nexport const shown = secret;\n",
    );
    run_git(
        Some(&public),
        &["push", &remote, &format!("HEAD:refs/heads/{REQUEST_NAME}")],
        "push the public view request revision",
    )
    .unwrap();
    git_head_oid(&public)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn public_view_request_diff_sees_hidden_files_from_full_main() {
    let (state, source) = request_fixture("dependency-request-diff-public-view").await;
    let main_oid = git_head_oid(&source);
    let request_id = start_public_view_request(&state).await;
    let head_oid =
        push_public_view_import_of_hidden_file(&state, "dependency-request-diff-public-clone")
            .await;

    let ready = expect_json(
        read_request_diff(&state, &request_id, Some(&bearer_header())).await,
        StatusCode::OK,
    )
    .await;

    assert_eq!(ready["status"], "Ready", "{ready}");
    let diff = &ready["diff"];
    assert_eq!(diff["base_commit_oid"], main_oid);
    assert_eq!(diff["head_commit_oid"], head_oid);
    assert_eq!(
        edge_pairs(&diff["added_edges"]),
        [("src/a.ts".into(), "internal/c.ts".into())]
    );
    assert_eq!(
        edge_pairs(&diff["removed_edges"]),
        [("src/a.ts".into(), "src/b.ts".into())]
    );
    assert_eq!(
        finding_pairs(&diff["new_crossings"]),
        [("src/a.ts".into(), "internal/c.ts".into())]
    );
    assert_eq!(diff["new_crossings"][0]["severity"], "Anyone");
    assert_eq!(finding_pairs(&diff["resolved_crossings"]), []);

    submit_request(router(state.clone()), &request_id, &bearer_header()).await;
    let merged = expect_json(
        api_request(
            router(state.clone()),
            "POST",
            &format!("/v1/repos/{TEST_REPO_ID}/requests/{request_id}/merge"),
            Some(&bearer_header()),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(merged["request"]["state"], "Merged", "{merged}");
    let after_merge = expect_json(
        read_request_diff(&state, &request_id, Some(&bearer_header())).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(after_merge, ready);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stacked_public_view_request_diff_preserves_parent_request_files() {
    let (state, _source) = request_fixture("dependency-request-diff-stacked-public-view").await;
    let parent_id = start_public_view_request(&state).await;
    let (origin, _server) = spawn_test_server(&state).await;
    let public = TempGitRepo(unique_test_path("dependency-request-diff-stacked-clone"));
    run_git(
        None,
        &[
            "clone",
            &format!("{origin}/git/public/{TEST_REPO_ID}"),
            public.to_str().unwrap(),
        ],
        "clone the public view",
    )
    .unwrap();
    let remote = format!("{origin}/git/private/{TEST_REPO_ID}");
    configure_bearer_header(&public, &remote, &bearer_header());
    commit_file(&public, "src/helper.ts", "export const helper = 1;\n");
    commit_file(&public, "src/editable.ts", "export const editable = 2;\n");
    run_git(
        Some(&public),
        &["push", &remote, &format!("HEAD:refs/heads/{REQUEST_NAME}")],
        "push parent public view request",
    )
    .unwrap();
    let parent_head = git_head_oid(&public);
    expect_json(
        api_request(
            router(state.clone()),
            "POST",
            &format!("/v1/repos/{TEST_REPO_ID}/requests/{parent_id}/submit"),
            Some(&bearer_header()),
            Some(&serde_json::json!({ "title": "parent", "description_markdown": "" }).to_string()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let parent_revision = state
        .metadata
        .requests()
        .latest_request_revision(&parent_id)
        .await
        .unwrap()
        .unwrap();

    let child = expect_json(
        api_request(
            router(state.clone()),
            "POST",
            &format!("/v1/repos/{TEST_REPO_ID}/requests"),
            Some(&bearer_header()),
            Some(
                &serde_json::json!({
                    "name": "dependency-diff-child",
                    "view": "public",
                    "base": {
                        "kind": "request",
                        "request_id": parent_id,
                        "revision_id": parent_revision.id,
                        "head_oid": parent_head,
                    }
                })
                .to_string(),
            ),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let child_id = child["request"]["id"].as_str().unwrap().to_string();
    commit_file(
        &public,
        "src/a.ts",
        "import { helper } from './helper';\nexport const shown = helper;\n",
    );
    commit_file(
        &public,
        "src/editable.ts",
        "import { secret } from '../internal/c';\nexport const editable = secret;\n",
    );
    run_git(
        Some(&public),
        &["push", &remote, "HEAD:refs/heads/dependency-diff-child"],
        "push child public view request",
    )
    .unwrap();
    let child_head = git_head_oid(&public);

    let ready = expect_json(
        read_request_diff(&state, &child_id, Some(&bearer_header())).await,
        StatusCode::OK,
    )
    .await;

    assert_eq!(ready["status"], "Ready", "{ready}");
    let diff = &ready["diff"];
    assert_eq!(diff["base_commit_oid"], parent_head);
    assert_eq!(diff["head_commit_oid"], child_head);
    assert_eq!(
        edge_pairs(&diff["added_edges"]),
        [
            ("src/a.ts".into(), "src/helper.ts".into()),
            ("src/editable.ts".into(), "internal/c.ts".into()),
        ]
    );
    assert_eq!(
        edge_pairs(&diff["removed_edges"]),
        [("src/a.ts".into(), "src/b.ts".into())]
    );
    assert_eq!(
        finding_pairs(&diff["new_crossings"]),
        [("src/editable.ts".into(), "internal/c.ts".into())]
    );
    assert_eq!(diff["new_crossings"][0]["severity"], "Anyone");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn public_view_request_landed_by_a_main_push_keeps_its_diff_after_later_main_commits() {
    let (state, source) = request_fixture("dependency-request-diff-pushed-merge").await;
    let request_id = start_public_view_request(&state).await;
    let head_oid =
        push_public_view_import_of_hidden_file(&state, "dependency-request-diff-pushed-clone")
            .await;
    submit_request(router(state.clone()), &request_id, &bearer_header()).await;
    let ready = expect_json(
        read_request_diff(&state, &request_id, Some(&bearer_header())).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(ready["status"], "Ready", "{ready}");

    let (origin, _server) = spawn_test_server(&state).await;
    let remote = format!("{origin}/git/private/{TEST_REPO_ID}");
    configure_bearer_header(&source, &remote, &bearer_header());
    run_git(
        Some(&source),
        &["fetch", &remote, &format!("refs/heads/{REQUEST_NAME}")],
        "fetch the request branch",
    )
    .unwrap();
    fs::write(
        source.join("src/a.ts"),
        "import { secret } from '../internal/c';\nexport const shown = secret;\n",
    )
    .unwrap();
    run_git(
        Some(&source),
        &["add", "-A"],
        "stage the merged view change",
    )
    .unwrap();
    let tree = git_stdout_text(&source, &["write-tree"], "write the merged tree").unwrap();
    let merge = git_stdout_text(
        &source,
        &[
            "-c",
            "user.name=Scope Test",
            "-c",
            "user.email=scope-test@example.test",
            "commit-tree",
            tree.trim(),
            "-p",
            "HEAD",
            "-p",
            &head_oid,
            "-m",
            "merge the public view request",
        ],
        "commit the merge",
    )
    .unwrap();
    run_git(
        Some(&source),
        &["reset", "--hard", merge.trim()],
        "move to the merge",
    )
    .unwrap();
    commit_file(&source, "src/later.ts", "export const later = 1;\n");
    configure_push_intent_header(&state, &source, &remote, &test_owner_id()).await;
    run_git(
        Some(&source),
        &[
            "push",
            &remote,
            &format!("HEAD:refs/heads/{DEFAULT_GIT_BRANCH}"),
        ],
        "push main carrying the request and a later commit",
    )
    .unwrap();

    let request = state
        .metadata
        .requests()
        .request_by_id(&request_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        request.state(),
        scope_domain::requests::RequestState::Merged
    );
    assert_eq!(
        request.merged_main_oid(),
        Some(git_head_oid(&source).as_str())
    );
    let after_landing = expect_json(
        read_request_diff(&state, &request_id, Some(&bearer_header())).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(after_landing, ready);
}
