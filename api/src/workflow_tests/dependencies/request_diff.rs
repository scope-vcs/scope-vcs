use super::*;

const REQUEST_NAME: &str = "dependency-diff-request";

const MAIN: &str = "import { shown } from './a';\nconsole.log(shown);\n";
const LEAK: &[u8] = b"import { secret } from '../internal/c';\nexport const leaked = secret;\n";
const A_LEAK: &[u8] = b"import { leaked } from './leak';\nexport const shown = leaked;\n";
const A_SECRET: &[u8] = b"import { secret } from '../internal/c';\nexport const shown = secret;\n";

async fn request_fixture() -> Native {
    let state = native_state(internal_private_config()).await;
    let files = [
        ("src/main.ts", MAIN),
        ("src/a.ts", A),
        ("src/b.ts", B),
        ("internal/c.ts", C),
    ];
    seed(&state, "add dependency diff fixture", &files).await;
    Native {
        app: router(state.clone()),
        state,
    }
}

async fn push_leaking_revision(native: &Native, request_id: &str) -> String {
    let files = [("/src/leak.ts", LEAK), ("/src/a.ts", A_LEAK)];
    native
        .revise_files(("private", &owner()), request_id, &files)
        .await
        .head_oid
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
    let native = request_fixture().await;
    let state = &native.state;
    let base_oid = main_oid(state).await;
    let request_id =
        crate::workflow_tests::requests::start_private_request(state, REQUEST_NAME, None).await;
    let owner = bearer_header();
    let before_push = expect_json(
        read_request_diff(state, &request_id, Some(&owner)).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(before_push["status"], "Pending", "{before_push}");
    assert_eq!(before_push["diff"], serde_json::Value::Null);

    let head_oid = push_leaking_revision(&native, &request_id).await;
    let ready = expect_json(
        read_request_diff(state, &request_id, Some(&owner)).await,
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
    let response = read_request_diff(state, &request_id, Some(&outsider)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(
        !response_json(response)
            .await
            .to_string()
            .contains("internal/c.ts")
    );
    assert_eq!(
        read_request_diff(state, "req_missing", Some(&owner))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        read_request_diff(state, &request_id, None).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn request_dependency_diff_reuses_the_cached_main_graph_for_its_base() {
    let native = request_fixture().await;
    let state = &native.state;
    let cached_oid = complete_analysis(state, reader_output()).await;
    assert_eq!(cached_oid, main_oid(state).await);
    let request_id =
        crate::workflow_tests::requests::start_private_request(state, REQUEST_NAME, None).await;
    push_leaking_revision(&native, &request_id).await;
    let ready = expect_json(
        read_request_diff(state, &request_id, Some(&bearer_header())).await,
        StatusCode::OK,
    )
    .await;
    let diff = &ready["diff"];
    assert_eq!(diff["base_commit_oid"], cached_oid);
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

async fn push_public_view_import_of_hidden_file(native: &Native, request_id: &str) -> String {
    let public = native.open("public", &owner()).await;
    let visible = manifest_paths(&public, "public");
    assert!(visible.contains(&"/src/a.ts".to_string()), "{visible:?}");
    assert!(
        !visible.contains(&"/internal/c.ts".to_string()),
        "{visible:?}"
    );
    assert!(manifest_paths(&public, "private").is_empty());
    native
        .revise_files(("public", &owner()), request_id, &[("/src/a.ts", A_SECRET)])
        .await
        .head_oid
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn public_view_request_diff_sees_hidden_files_from_full_main() {
    let native = request_fixture().await;
    let state = &native.state;
    let base_oid = main_oid(state).await;
    let request_id = start_public_view_request(state).await;
    let head_oid = push_public_view_import_of_hidden_file(&native, &request_id).await;

    let ready = expect_json(
        read_request_diff(state, &request_id, Some(&bearer_header())).await,
        StatusCode::OK,
    )
    .await;

    assert_eq!(ready["status"], "Ready", "{ready}");
    let diff = &ready["diff"];
    assert_eq!(diff["base_commit_oid"], base_oid);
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

    let (status, merged) = native.submit_and_merge(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(merged["request"]["state"], "Merged", "{merged}");
    assert_ne!(main_oid(state).await, base_oid);
    let after_merge = expect_json(
        read_request_diff(state, &request_id, Some(&bearer_header())).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(after_merge, ready);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stacked_public_view_request_diff_preserves_parent_request_files() {
    let native = request_fixture().await;
    let state = &native.state;
    let author = ("public", owner());
    let author = (author.0, author.1.as_str());
    let parent_id = start_public_view_request(state).await;
    let parent = native
        .revise_files(
            author,
            &parent_id,
            &[
                ("/src/helper.ts", b"export const helper = 1;\n"),
                ("/src/editable.ts", b"export const editable = 2;\n"),
            ],
        )
        .await;
    native.submit(&owner(), &parent_id).await;
    let child_id = native
        .start_with(
            &owner(),
            serde_json::json!({
                "name": "dependency-diff-child",
                "view": "public",
                "base": {
                    "kind": "request",
                    "request_id": parent_id,
                    "revision_id": parent.revision_id,
                    "head_oid": parent.head_oid,
                }
            }),
        )
        .await;
    let child = native
        .revise_files(
            author,
            &child_id,
            &[
                (
                    "/src/a.ts",
                    b"import { helper } from './helper';\nexport const shown = helper;\n",
                ),
                (
                    "/src/editable.ts",
                    b"import { secret } from '../internal/c';\nexport const editable = secret;\n",
                ),
            ],
        )
        .await;

    let ready = expect_json(
        read_request_diff(state, &child_id, Some(&bearer_header())).await,
        StatusCode::OK,
    )
    .await;

    assert_eq!(ready["status"], "Ready", "{ready}");
    let diff = &ready["diff"];
    assert_eq!(diff["base_commit_oid"], parent.head_oid);
    assert_eq!(diff["head_commit_oid"], child.head_oid);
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
async fn public_view_request_keeps_its_diff_after_landing_and_later_main_commits() {
    let native = request_fixture().await;
    let state = &native.state;
    let request_id = start_public_view_request(state).await;
    push_public_view_import_of_hidden_file(&native, &request_id).await;
    native.submit(&owner(), &request_id).await;
    let ready = expect_json(
        read_request_diff(state, &request_id, Some(&bearer_header())).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(ready["status"], "Ready", "{ready}");

    let (status, merged) = native.merge_request(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    let landed_oid = main_oid(state).await;
    let later = [("src/later.ts", "export const later = 1;\n")];
    let later_oid = seed(state, "commit after the landed request", &later).await;
    assert_ne!(later_oid, landed_oid);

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
    assert_eq!(request.merged_main_oid(), Some(landed_oid.as_str()));
    let after_landing = expect_json(
        read_request_diff(state, &request_id, Some(&bearer_header())).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(after_landing, ready);
}
