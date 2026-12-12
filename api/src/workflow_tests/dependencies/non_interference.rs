use super::*;
use crate::dependency_analysis::analyze_claim_for_tests;
use scope_domain::{
    dependency_analysis::DependencyCheckStatus,
    views::{ViewDefinition, ViewReaders, ViewZones, Views},
};
use scope_postgres::db::DependencyAnalysisClaim;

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

async fn analyzed_repository(message: &str, hidden: &[(&str, &str)]) -> AppState {
    analyzed_claim(message, hidden).await.0
}

async fn analyzed_claim(
    message: &str,
    hidden: &[(&str, &str)],
) -> (AppState, DependencyAnalysisClaim) {
    let state = native_state(projection_config()).await;
    let files = VISIBLE_FILES
        .iter()
        .chain(hidden)
        .copied()
        .collect::<Vec<_>>();
    let main_oid = seed(&state, message, &files).await;
    let claim = state
        .metadata
        .jobs()
        .claim_dependency_analysis(
            "dependency-projection-test",
            DEPENDENCY_ANALYZER_VERSION,
            unix_now(),
            60,
            &[],
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claim.head_oid, main_oid);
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
