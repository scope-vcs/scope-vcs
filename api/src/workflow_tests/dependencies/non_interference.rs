use super::*;
use scope_domain::{
    dependency_analysis::DependencyCheckStatus,
    views::{ViewDefinition, ViewReaders, ViewZones, Views},
};
use scope_postgres::db::{DependencyAnalysisClaim, MaintainerDependencyGraphState};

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

const HIDDEN_MARKERS: [&str; 6] = [
    "private/",
    "secret",
    "broken",
    "tsconfig",
    "oversized",
    "4 MB",
];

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
    let state = configured_state(projection_config()).await;
    let files = VISIBLE_FILES
        .iter()
        .chain(hidden)
        .copied()
        .collect::<Vec<_>>();
    seed(&state, message, &files).await;
    let claim = analyze_main(&state).await;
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

async fn full_state(state: &AppState) -> MaintainerDependencyGraphState {
    state
        .metadata
        .repositories()
        .maintainer_dependency_graph_state("owner", "repo", &test_owner_id())
        .await
        .unwrap()
        .unwrap()
}

async fn full_graph(state: &AppState) -> DependencyGraph {
    let key = full_state(state).await.graph_key.unwrap();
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
    let padding = format!("{}\n", " \n".repeat(2 * 1024 * 1024));
    let settings = format!("{}{padding}", REPO_A_HIDDEN_FILES[0].1);
    let source = format!("export const hidden = 1;{padding}");
    let mut oversized = Vec::new();
    for (path, text, full_status) in [
        (
            "private/oversized.json",
            &padding,
            DependencyCheckStatus::Ready,
        ),
        (
            "private/oversized.ts",
            &source,
            DependencyCheckStatus::Failed,
        ),
        ("tsconfig.json", &settings, DependencyCheckStatus::Failed),
    ] {
        let repo = analyzed_repository(path, &[(path, text)]).await;
        let full = full_state(&repo).await;
        assert_eq!(full.status, full_status, "{path}");
        assert_eq!(
            full.graph_key.is_none(),
            full_status == DependencyCheckStatus::Failed
        );
        oversized.push(repo);
    }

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
        let mut others = vec![b];
        for repo in &oversized {
            others.push(projection(repo, view_id).await);
        }
        for other in &others {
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
        for projection in others.iter().chain([&a]) {
            let rendered = format!("{:?}", projection.graph);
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
async fn a_hidden_file_that_visible_settings_extend_changes_no_view_at_any_size() {
    let settings = (
        "public/tsconfig.json",
        "{\"extends\":\"../private/base.json\"}\n",
    );
    let small = "{\"compilerOptions\":{\"paths\":{\"@alias/*\":[\"../public/*\"]}}}\n";
    let large = format!("{small}{}", " \n".repeat(2 * 1024 * 1024));
    let absent = analyzed_repository("extended-absent", &[settings]).await;
    for (base, full_status) in [
        (small, DependencyCheckStatus::Ready),
        (&large, DependencyCheckStatus::Failed),
    ] {
        let files = [settings, ("private/base.json", base)];
        let repo = analyzed_repository("extended-hidden", &files).await;
        assert_eq!(full_state(&repo).await.status, full_status);
        for view_id in ["public", "partners"] {
            let expected = projection(&absent, view_id).await;
            let shown = projection(&repo, view_id).await;
            assert_eq!(shown.status, expected.status, "{view_id}");
            assert_eq!(shown.error, expected.error, "{view_id}");
            assert_eq!(shown.view_manifest_hash, expected.view_manifest_hash);
            assert_eq!(
                without_commit(&shown.graph),
                without_commit(&expected.graph)
            );
        }
    }
}
