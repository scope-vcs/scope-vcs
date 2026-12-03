use super::*;
use crate::dependency_analysis::{analyze_claim_for_tests, project_views_for_tests};
use scope_domain::{
    dependency_analysis::DependencyCheckStatus,
    views::{ViewDefinition, ViewReaders, ViewZones, Views},
};
use scope_postgres::db::{DependencyAnalysisClaim, ViewProjectionWriteInput};

const VISIBLE_FILES: &[(&str, &str)] = &[
    (
        "public/app.ts",
        "import { help } from './helper';\nimport { util } from '@alias/util';\nexport const app = help + util;\n",
    ),
    ("public/helper.ts", "export const help = 1;\n"),
    ("public/util.ts", "export const util = 2;\n"),
    (
        "partners/sdk.ts",
        "import { help } from '../public/helper';\nexport const sdk = help;\n",
    ),
];

const REPO_A_HIDDEN_FILES: &[(&str, &str)] = &[
    (
        "tsconfig.json",
        "{\"compilerOptions\":{\"baseUrl\":\".\",\"paths\":{\"@alias/*\":[\"public/*\"],\"@vault/*\":[\"private/*\"]}}}\n",
    ),
    (
        "private/secret.ts",
        "import { help } from '../public/helper';\nimport { broken } from './broken';\nexport const secret = help + broken;\n",
    ),
    ("private/broken.ts", "export const broken = (;\n"),
];

const REPO_B_HIDDEN_FILES: &[(&str, &str)] = &[
    ("private/notes.md", "unrelated hidden notes\n"),
    ("private/assets/logo.svg", "<svg></svg>\n"),
];

const HIDDEN_MARKERS: [&str; 4] = ["private/", "secret", "broken", "tsconfig"];

pub(super) fn view(id: &str) -> ViewId {
    ViewId::parse(id).unwrap()
}

pub(super) fn zone(id: &str) -> ZoneId {
    ZoneId::parse(id).unwrap()
}

pub(super) fn projection_config() -> scope_domain::repo_config::RepoConfig {
    let mut config = repo_config(zone("private"));
    let builtin = Views::builtin();
    let mut zones = builtin.zones().to_vec();
    zones.push(zone("partner-sdk"));
    let mut definitions = builtin.iter().cloned().collect::<Vec<_>>();
    definitions.push(ViewDefinition {
        id: view("partners"),
        name: "Partners".to_string(),
        zones: ViewZones::Some([zone("public"), zone("partner-sdk")].into()),
        readers: ViewReaders::Assigned,
    });
    config.views = Views::new(zones, definitions).unwrap();
    config.files.rules = [("/public/**", "public"), ("/partners/**", "partner-sdk")]
        .into_iter()
        .map(|(path, file_zone)| RepoConfigFileRule {
            path: path.to_string(),
            zone: zone(file_zone),
        })
        .collect();
    config
}

async fn analyzed_repository(label: &str, hidden: &[(&str, &str)]) -> AppState {
    analyzed_claim(label, hidden).await.0
}

async fn analyzed_claim(
    label: &str,
    hidden: &[(&str, &str)],
) -> (AppState, DependencyAnalysisClaim) {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let source = temp_git_repo(label);
    for (path, content) in VISIBLE_FILES.iter().chain(hidden) {
        let path = source.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    run_git(Some(&source), &["add", "-A"], "stage projection fixture").unwrap();
    commit_all(&source, "add projection fixture");
    let bare = clone_test_repo(&source, &format!("{label}-bare"), true);
    apply_first_push_from_staging_repo(&state, &bare, projection_config()).await;
    let claim = state
        .metadata
        .jobs()
        .claim_dependency_analysis(
            "dependency-projection-test",
            DEPENDENCY_ANALYZER_VERSION,
            unix_now(),
            60,
        )
        .await
        .unwrap()
        .unwrap();
    analyze_claim_for_tests(&state, claim.clone())
        .await
        .unwrap();
    (state, claim)
}

struct Projection {
    status: DependencyCheckStatus,
    error: Option<String>,
    view_manifest_hash: String,
    graph: DependencyGraph,
}

async fn projection(state: &AppState, view_id: &str) -> Projection {
    let owner_id = test_owner_id();
    let projected = state
        .metadata
        .repositories()
        .projected_view_dependency_graph_state(
            "owner",
            "repo",
            Some(owner_id.as_str()),
            Some(&view(view_id)),
            None,
        )
        .await
        .unwrap()
        .unwrap();
    let key = projected.graph_key.unwrap();
    let graph = state
        .metadata
        .repositories()
        .load_dependency_graph(&key)
        .await
        .unwrap()
        .unwrap();
    Projection {
        status: projected.status,
        error: projected.error,
        view_manifest_hash: key.view_manifest_hash,
        graph,
    }
}

async fn full_graph(state: &AppState) -> DependencyGraph {
    let key = state
        .metadata
        .repositories()
        .maintainer_dependency_graph_state("owner", "repo", &test_owner_id())
        .await
        .unwrap()
        .unwrap()
        .graph_key
        .unwrap();
    state
        .metadata
        .repositories()
        .load_dependency_graph(&key)
        .await
        .unwrap()
        .unwrap()
}

fn without_commit(graph: &DependencyGraph) -> DependencyGraph {
    DependencyGraph {
        commit_oid: String::new(),
        ..graph.clone()
    }
}

fn file_edges(graph: &DependencyGraph) -> Vec<(String, String)> {
    let mut edges = Vec::new();
    for (source, node) in graph.nodes.iter().enumerate() {
        let start = graph.forward_offsets[source] as usize;
        let end = graph.forward_offsets[source + 1] as usize;
        for target in &graph.forward_targets[start..end] {
            edges.push((node.key.clone(), graph.nodes[*target as usize].key.clone()));
        }
    }
    edges
}

fn edge(source: &str, target: &str) -> (String, String) {
    (source.to_string(), target.to_string())
}

async fn read_projections(state: &AppState, authorization: Option<&str>) -> Response {
    read_dependencies(state, "/projections", authorization).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hidden_files_never_change_what_a_view_projection_resolves() {
    let repo_a = analyzed_repository("projection-non-interference-a", REPO_A_HIDDEN_FILES).await;
    let repo_b = analyzed_repository("projection-non-interference-b", REPO_B_HIDDEN_FILES).await;
    let oversized = format!("[{}]\n", "0,".repeat(2 * 1024 * 1024));
    let repo_c = analyzed_repository(
        "projection-non-interference-c",
        &[("private/oversized.json", oversized.as_str())],
    )
    .await;
    let failed_full = repo_c
        .metadata
        .repositories()
        .maintainer_dependency_graph_state("owner", "repo", &test_owner_id())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(failed_full.status, DependencyCheckStatus::Failed);
    assert!(failed_full.graph_key.is_none());

    let full_a = full_graph(&repo_a).await;
    let full_b = full_graph(&repo_b).await;
    assert!(file_edges(&full_a).contains(&edge("public/app.ts", "public/util.ts")));
    assert!(!file_edges(&full_b).contains(&edge("public/app.ts", "public/util.ts")));
    assert!(format!("{full_a:?}").contains("private/secret.ts"));
    assert_ne!(without_commit(&full_a), without_commit(&full_b));

    for (view_id, expected_edge) in [
        ("public", edge("public/app.ts", "public/helper.ts")),
        ("partners", edge("partners/sdk.ts", "public/helper.ts")),
    ] {
        let a = projection(&repo_a, view_id).await;
        let b = projection(&repo_b, view_id).await;
        let c = projection(&repo_c, view_id).await;
        for other in [&b, &c] {
            assert_eq!(
                (a.status, &a.error),
                (other.status, &other.error),
                "{view_id}"
            );
            assert_eq!(a.view_manifest_hash, other.view_manifest_hash, "{view_id}");
            assert_eq!(
                without_commit(&a.graph),
                without_commit(&other.graph),
                "{view_id}"
            );
        }
        assert_eq!(a.status, DependencyCheckStatus::Ready, "{view_id}");
        assert!(file_edges(&a.graph).contains(&expected_edge), "{view_id}");
        assert!(!file_edges(&a.graph).contains(&edge("public/app.ts", "public/util.ts")));
        for graph in [&a.graph, &b.graph, &c.graph] {
            let rendered = format!("{graph:?}");
            for marker in HIDDEN_MARKERS {
                assert!(
                    !rendered.contains(marker),
                    "{view_id} leaks {marker}: {rendered}"
                );
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn maintainers_see_resolutions_a_hidden_config_changes_and_outsiders_do_not() {
    let repo_a = analyzed_repository("projection-divergence-a", REPO_A_HIDDEN_FILES).await;
    let repo_b = analyzed_repository("projection-divergence-b", REPO_B_HIDDEN_FILES).await;

    let response = read_projections(&repo_a, Some(&bearer_header())).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = response_json(response).await;
    assert_eq!(body["status"], "Ready");
    assert_eq!(body["commit_oid"], full_graph(&repo_a).await.commit_oid);
    let projections = body["projections"].as_array().unwrap();
    assert_eq!(
        projections
            .iter()
            .map(|projection| projection["view_id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["public", "partners"]
    );
    for projection in projections {
        let view_id = projection["view_id"].as_str().unwrap();
        assert_eq!(projection["status"], "Ready", "{view_id}");
        assert_eq!(projection["error"], serde_json::Value::Null, "{view_id}");
        assert_eq!(projection["comparison_available"], true, "{view_id}");
        assert_eq!(
            projection["divergent_resolutions"],
            serde_json::json!([{
                "view_id": view_id,
                "source_path": "public/app.ts",
                "full_target": "public/util.ts",
                "projected_target": null,
                "edge_kind": "Import",
            }]),
            "{view_id}"
        );
    }
    assert_eq!(projections[1]["view_name"], "Partners");
    assert_eq!(
        projections[1]["view_manifest_hash"],
        projection(&repo_a, "partners").await.view_manifest_hash
    );

    let unaffected = response_json(read_projections(&repo_b, Some(&bearer_header())).await).await;
    for projection in unaffected["projections"].as_array().unwrap() {
        assert_eq!(projection["comparison_available"], true);
        assert_eq!(projection["divergent_resolutions"], serde_json::json!([]));
    }

    assert_eq!(
        read_projections(&repo_a, None).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let outsider = bearer_header_for("projection_outsider", "projection-outsider@example.com");
    let refused = read_projections(&repo_a, Some(&outsider)).await;
    assert_eq!(refused.status(), StatusCode::NOT_FOUND);
    let refused = response_json(refused).await.to_string();
    assert!(!refused.contains("public/util.ts"), "{refused}");
}

async fn record_failure(
    state: &AppState,
    claim: &DependencyAnalysisClaim,
    view_id: &str,
    terminal: bool,
    error: &str,
) {
    let view_manifest_hash = projection(state, view_id).await.view_manifest_hash;
    state
        .metadata
        .jobs()
        .save_view_dependency_projection(
            ViewProjectionWriteInput {
                repo_id: claim.incarnation.repository_id().to_string(),
                incarnation_id: claim.incarnation.incarnation_id().to_string(),
                repo_version: claim.content_version,
                head_oid: claim.git_head.head_oid.clone(),
                view_id: view(view_id),
                view_manifest_hash,
                extractor_versions_key: ExtractorVersions::js_ts_default().canonical_key(),
                status: DependencyCheckStatus::Failed,
                terminal_failure: terminal,
                error: Some(error.to_string()),
                graph: None,
            },
            unix_now(),
        )
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn retried_projection_batches_skip_views_whose_current_projection_settled() {
    let (state, claim) = analyzed_claim("projection-retry", REPO_B_HIDDEN_FILES).await;
    record_failure(&state, &claim, "public", true, "settled before the retry").await;
    record_failure(&state, &claim, "partners", false, "retry me").await;

    project_views_for_tests(&state, &claim).await.unwrap();

    let skipped = projection(&state, "public").await;
    assert_eq!(skipped.status, DependencyCheckStatus::Failed);
    assert_eq!(skipped.error.as_deref(), Some("settled before the retry"));
    let retried = projection(&state, "partners").await;
    assert_eq!(retried.status, DependencyCheckStatus::Ready);
    assert_eq!(retried.error, None);
    assert!(file_edges(&retried.graph).contains(&edge("partners/sdk.ts", "public/helper.ts")));
}
