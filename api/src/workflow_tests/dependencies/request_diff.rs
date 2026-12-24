use super::*;

const REQUEST_NAME: &str = "dependency-diff-request";

const MAIN: &str = "import { shown } from './a';\nconsole.log(shown);\n";
const LEAK: &[u8] = b"import { secret } from '../internal/c';\nexport const leaked = secret;\n";
const A_LEAK: &[u8] = b"import { leaked } from './leak';\nexport const shown = leaked;\n";
const A_SECRET: &[u8] = b"import { secret } from '../internal/c';\nexport const shown = secret;\n";

async fn request_fixture() -> Native {
    let state = configured_state(internal_private_config()).await;
    let files = [
        ("src/main.ts", MAIN),
        ("src/a.ts", A),
        ("src/b.ts", B),
        ("internal/c.ts", C),
    ];
    seed(&state, "add dependency diff fixture", &files).await;
    Native::of(state)
}

async fn push_leaking_revision(native: &Native, request_id: &str) -> String {
    let files = [("/src/leak.ts", LEAK), ("/src/a.ts", A_LEAK)];
    native
        .revise_files(("private", &owner()), request_id, &files)
        .await
        .head_oid
}

fn diff_uri(request_id: &str) -> String {
    format!("/v1/repos/owner/repo/requests/{request_id}/dependencies")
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
    let base_oid = native_main_oid(state).await;
    let request_id =
        crate::workflow_tests::requests::start_private_request(state, REQUEST_NAME, None).await;
    let owner = bearer_header();
    let uri = diff_uri(&request_id);
    let before_push = state.get(&uri, &owner).ok().await;
    assert_eq!(before_push["status"], "Pending", "{before_push}");
    assert_eq!(before_push["diff"], serde_json::Value::Null);

    let head_oid = push_leaking_revision(&native, &request_id).await;
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut blocked = state.clone();
    blocked.data_dir = Arc::new(file.path().to_path_buf());
    let read = |state: &AppState| state.get(&uri, &owner).ok();
    let failed = read(&blocked).await;
    assert_eq!(failed["status"], "Failed");
    let ready = read(state).await;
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

    assert_eq!(read(&blocked).await, ready);
    seed(state, "move main", &[("src/other.ts", "export {};\n")]).await;
    assert_eq!(read(&blocked).await, ready);
    set_test_file_zones(state, &[]).await;
    let relabeled = read(state).await;
    assert_eq!(finding_pairs(&relabeled["diff"]["new_crossings"]), []);
    let next = native
        .revise_files(("private", &owner), &request_id, &[("/src/a.ts", A_SECRET)])
        .await;
    let updated = read(state).await;
    assert_eq!(updated["diff"]["head_commit_oid"], next.head_oid);
    let (status, merged) = native.submit_and_merge(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(read(&blocked).await, updated);
    native.prune_public().await;
    let pruned = read(state).await;
    assert_eq!(pruned["status"], "Unsupported");
    assert!(pruned["diff"].is_null());

    let outsider = bearer_header_for("dependency_outsider", "dependency-outsider@example.com");
    let response = state.get(&uri, &outsider).expect(StatusCode::NOT_FOUND);
    assert!(!response.await.to_string().contains("internal/c.ts"));
    state
        .get(diff_uri("req_missing"), &owner)
        .expect_status(StatusCode::NOT_FOUND)
        .await;
    state
        .get(&uri, None)
        .expect_status(StatusCode::UNAUTHORIZED)
        .await;
}

async fn start_public_view_request(state: &AppState, author: &str) -> String {
    let started = state
        .post(
            format!("/v1/repos/{TEST_REPO_ID}/requests"),
            author,
            serde_json::json!({ "name": REQUEST_NAME, "view": "public" }),
        )
        .ok()
        .await;
    assert_eq!(started["request"]["view"], "public", "{started}");
    started["request"]["id"].as_str().unwrap().to_string()
}

async fn push_public_view_import_of_hidden_file(
    native: &Native,
    (request_id, author): (&str, &str),
) -> String {
    let public = native.open("public", &owner()).await;
    let visible = manifest_paths(&public, "public");
    assert!(visible.contains(&"/src/a.ts".to_string()), "{visible:?}");
    assert!(
        !visible.contains(&"/internal/c.ts".to_string()),
        "{visible:?}"
    );
    assert!(manifest_paths(&public, "private").is_empty());
    native
        .revise_files(("public", author), request_id, &[("/src/a.ts", A_SECRET)])
        .await
        .head_oid
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn public_view_request_diff_sees_hidden_files_from_full_main() {
    let native = request_fixture().await;
    let state = &native.state;
    let base_oid = native_main_oid(state).await;
    let pusher = RepositoryMemberPermissions {
        can_push: true,
        can_change_file_visibility: false,
        view: view("public"),
    };
    let identity = (
        "dependency_author",
        "dependency-author",
        "author@example.com",
    );
    let author = add_test_member(state, identity, pusher).await;
    let request_id = start_public_view_request(state, &author).await;
    let pushed = (request_id.as_str(), author.as_str());
    let head_oid = push_public_view_import_of_hidden_file(&native, pushed).await;
    native.submit(&author, &request_id).await;
    analyze_main(state).await;
    let read = || state.get(diff_uri(&request_id), &bearer_header()).ok();

    let ready = read().await;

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

    let moved = seed(
        state,
        "move main",
        &[("internal/c.ts", "export const secret = 7;")],
    )
    .await;
    let ready = read().await;
    assert_eq!(ready["diff"]["base_commit_oid"], moved);
    assert_eq!(ready["diff"]["head_commit_oid"], head_oid);
    let (status, merged) = native.merge_request(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(merged["request"]["state"], "Merged", "{merged}");
    assert_ne!(native_main_oid(state).await, base_oid);
    let after_merge = read().await;
    assert_eq!(after_merge, ready);
    let (status, denied) = state.get(diff_uri(&request_id), &author).bytes().await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(!String::from_utf8_lossy(&denied).contains("internal/c.ts"));
    native.prune_public().await;
    let pruned = read().await;
    assert_eq!(pruned["status"], "Unsupported");
    assert!(pruned["diff"].is_null());
}
