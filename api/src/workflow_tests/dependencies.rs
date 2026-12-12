use super::native_vcs::{Native, manifest_paths, owner};
use super::*;
use scope_domain::{
    dependency_analysis::{
        AnalyzerOutput, DEPENDENCY_ANALYZER_VERSION, DependencyEdge, DependencyEdgeKind,
        StoredDependencyAnalysis,
    },
    dependency_graph::DependencyGraph,
    repo_config::RepoConfigFileRule,
};
use scope_postgres::db::DependencyCompletion;

const A: &str = "import { value } from './b';\nexport const shown = value;\n";
const B: &str = "import { secret } from '../internal/c';\nexport const value = secret;\n";
const C: &str = "export const secret = 42;\n";

async fn native_state(config: RepoConfig) -> AppState {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, move |repo| {
            config.validate().unwrap();
            repo.policy = Policy::new(config.files.default.clone());
            repo.repo_config = config;
            repo.bump_content_version();
        })
        .await
        .unwrap();
    state
}

async fn seed(state: &AppState, message: &str, files: &[(&str, &str)]) -> String {
    let paths = files
        .iter()
        .map(|(path, _)| format!("/{path}"))
        .collect::<Vec<_>>();
    let files = paths
        .iter()
        .zip(files)
        .map(|(path, (_, content))| (path.as_str(), *content))
        .collect::<Vec<_>>();
    seed_main(state, message, &files).await;
    main_oid(state).await
}

async fn main_oid(state: &AppState) -> String {
    state
        .metadata
        .native_vcs()
        .main_state(TEST_REPO_ID)
        .await
        .unwrap()
        .unwrap()
        .main_oid
}

fn internal_private_config() -> RepoConfig {
    let mut config = repo_config(ZoneId::parse("public").unwrap());
    config.files.rules.push(RepoConfigFileRule {
        path: "/internal/**".to_string(),
        zone: ZoneId::parse("private").unwrap(),
    });
    config
}

async fn dependency_fixture() -> AppState {
    let state = native_state(internal_private_config()).await;
    let files = [("src/b.ts", B), ("internal/c.ts", C), ("src/a.ts", A)];
    seed(&state, "add dependency fixture", &files).await;
    state
}

fn reader_output() -> AnalyzerOutput {
    AnalyzerOutput {
        analyzer_version: DEPENDENCY_ANALYZER_VERSION.to_string(),
        analyzed_files: vec!["src/b.ts".into(), "internal/c.ts".into()],
        unsupported_files: Vec::new(),
        edges: vec![DependencyEdge {
            source_path: "src/b.ts".into(),
            target_path: "internal/c.ts".into(),
            kind: DependencyEdgeKind::Import,
        }],
        gaps: Vec::new(),
        discovered_roots: Vec::new(),
    }
}

fn map_output() -> AnalyzerOutput {
    let mut output = reader_output();
    output.analyzed_files.push("src/a.ts".into());
    output.edges.push(DependencyEdge {
        source_path: "src/a.ts".into(),
        target_path: "src/b.ts".into(),
        kind: DependencyEdgeKind::Import,
    });
    output
}

async fn read_closure(state: &AppState, authorization: Option<&str>) -> Response {
    read_dependencies(state, "/closure", authorization).await
}

async fn read_dependencies(
    state: &AppState,
    suffix: &str,
    authorization: Option<&str>,
) -> Response {
    api_request(
        router(state.clone()),
        "GET",
        &format!("/v1/repos/owner/repo/dependencies{suffix}"),
        authorization,
        None,
    )
    .await
}

async fn read_dependency_json(state: &AppState, suffix: &str) -> serde_json::Value {
    let response = read_dependencies(state, suffix, Some(&bearer_header())).await;
    assert_eq!(response.status(), StatusCode::OK, "{suffix}");
    response_json(response).await
}

async fn complete_analysis(state: &AppState, output: AnalyzerOutput) -> String {
    let now = unix_now();
    let claim = state
        .metadata
        .jobs()
        .claim_dependency_analysis(
            "dependency-map-test",
            DEPENDENCY_ANALYZER_VERSION,
            now,
            60,
            &[],
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claim.head_oid, main_oid(state).await);
    let graph = DependencyGraph::from_analysis(
        &StoredDependencyAnalysis::from_output(&claim.head_oid, output).unwrap(),
    );
    assert_eq!(
        state
            .metadata
            .jobs()
            .complete_dependency_analysis_claim(&claim, graph, now + 1)
            .await
            .unwrap(),
        DependencyCompletion::Completed
    );
    claim.head_oid
}

async fn add_read_only_member(state: &AppState) -> String {
    let member_id =
        scope_postgres::db::scope_user_id_for_auth_identity("clerk", "dependency_member");
    state
        .metadata
        .auth()
        .insert_user_for_tests(test_user(
            &member_id,
            "dependency-member",
            "dependency-member@example.com",
        ))
        .await
        .unwrap();
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, |repo| {
            repo.collaboration.members.push(test_repository_member(
                TEST_REPO_ID,
                &member_id,
                RepositoryMemberPermissions::read_only(ViewId::parse("private").unwrap()),
            ));
        })
        .await
        .unwrap();
    bearer_header_for("dependency_member", "dependency-member@example.com")
}

#[tokio::test]
async fn dependency_closure_is_persisted_and_maintainer_only() {
    let state = dependency_fixture().await;
    let member = add_read_only_member(&state).await;
    let owner = bearer_header();
    assert_eq!(
        read_dependencies(&state, "", Some(&owner)).await.status(),
        StatusCode::NOT_FOUND
    );
    let pending = read_closure(&state, Some(&owner)).await;
    assert_eq!(pending.status(), StatusCode::OK);
    let pending = response_json(pending).await;
    assert_eq!(pending["status"], "Pending");
    assert_eq!(pending["matrix"], serde_json::Value::Null);

    let head_oid = complete_analysis(&state, reader_output()).await;
    let owner_result = response_json(read_closure(&state, Some(&owner)).await).await;
    let member_result = response_json(read_closure(&state, Some(&member)).await).await;
    assert_eq!(owner_result, member_result);
    assert_eq!(owner_result["status"], "Ready");
    assert_eq!(owner_result["matrix"]["commit_oid"], head_oid);
    assert_eq!(owner_result["matrix"]["total_crossings"], 1);
    assert_eq!(
        read_closure(&state, None).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let outsider = bearer_header_for("dependency_outsider", "dependency-outsider@example.com");
    let outsider = read_closure(&state, Some(&outsider)).await;
    assert_eq!(outsider.status(), StatusCode::NOT_FOUND);
    assert!(
        !response_json(outsider)
            .await
            .to_string()
            .contains("internal/c.ts")
    );
    assert!(
        state
            .metadata
            .jobs()
            .claim_dependency_analysis(
                "after-read",
                DEPENDENCY_ANALYZER_VERSION,
                unix_now() + 2,
                60,
                &[]
            )
            .await
            .unwrap()
            .is_none(),
        "reading a closure matrix must not enqueue another analysis"
    );

    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, |repo| {
            repo.collaboration.members.clear();
        })
        .await
        .unwrap();
    assert_eq!(
        read_closure(&state, Some(&member)).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn view_closure_matrix_reports_crossings_between_views() {
    let state = dependency_fixture().await;
    let pending = read_dependency_json(&state, "/closure").await;
    assert_eq!(pending["status"], "Pending");
    assert_eq!(pending["matrix"], serde_json::Value::Null);

    let head_oid = complete_analysis(&state, map_output()).await;
    let ready = read_dependency_json(&state, "/closure").await;
    assert_eq!(ready["status"], "Ready");
    let matrix = &ready["matrix"];
    assert_eq!(matrix["commit_oid"], head_oid);
    assert_eq!(matrix["total_confirmed_edges"], 2);
    assert_eq!(matrix["total_crossings"], 1);
    let views = matrix["views"]
        .as_array()
        .unwrap()
        .iter()
        .map(|view| {
            (
                view["id"].as_str().unwrap(),
                view["anyone"].as_bool().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert!(views.contains(&("public", true)), "{views:?}");
    assert!(views.contains(&("private", false)), "{views:?}");
    let cell = |source: &str, target: &str| {
        matrix["cells"]
            .as_array()
            .unwrap()
            .iter()
            .find(|cell| cell["source_label"] == source && cell["target_label"] == target)
            .cloned()
            .unwrap()
    };
    assert_eq!(
        cell("public", "private"),
        serde_json::json!({
            "source_label": "public",
            "target_label": "private",
            "edge_count": 1,
            "crossing": true,
            "exposed_views": ["public"],
            "severity": "Anyone",
            "sample_edges": [{
                "source_path": "src/b.ts",
                "target_path": "internal/c.ts",
                "source_label": "public",
                "target_label": "private",
                "exposed_views": ["public"],
                "severity": "Anyone",
            }],
        })
    );
    let internal = cell("public", "public");
    assert_eq!(internal["edge_count"], 1);
    assert_eq!(internal["crossing"], false);
    assert_eq!(internal["severity"], serde_json::Value::Null);
    assert_eq!(internal["sample_edges"], serde_json::json!([]));
}

mod non_interference;
mod request_diff;
mod viewer_exposure;
