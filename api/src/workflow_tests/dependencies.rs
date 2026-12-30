use super::native_vcs::{Native, manifest_paths, owner};
use super::*;
use crate::background_work::StopSignal;
use crate::dependency_analysis::{Queue, analyze_claim_for_tests, analyze_until_idle};
use scope_dependency_analyzer::file_memory::{
    FileMemory, LEARNED_FINDINGS_FILE, SOURCE_CONTENTS_FILE, SourceContent,
};
use scope_domain::{
    dependency_analysis::{
        AnalyzerOutput, DEPENDENCY_ANALYZER_VERSION, DependencyEdge, DependencyEdgeKind,
        DependencyGap, ExtractorVersions, POLYGLOT_FAILURE_GAP, StoredDependencyAnalysis,
    },
    dependency_graph::DependencyGraph,
    repo_config::RepoConfigFileRule,
};
use scope_postgres::db::{DependencyAnalysisClaim, DependencyCompletion};

const A: &str = "import { value } from './b';\nexport const shown = value;\n";
const B: &str = "import { secret } from '../internal/c';\nexport const value = secret;\n";
const C: &str = "export const secret = 42;\n";
const DEPENDENCIES: &str = "/v1/repos/owner/repo/dependencies";
const CLOSURE: &str = "/v1/repos/owner/repo/dependencies/closure";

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
    native_main_oid(state).await
}

fn internal_private_config() -> RepoConfig {
    let mut config = repo_config(zone("public"));
    config.files.rules.push(RepoConfigFileRule {
        path: "/internal/**".to_string(),
        zone: zone("private"),
    });
    config
}

async fn dependency_fixture() -> AppState {
    let state = configured_state(internal_private_config()).await;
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

pub(super) async fn claim_analysis(state: &AppState, now: u64) -> Option<DependencyAnalysisClaim> {
    let jobs = state.metadata.jobs();
    let claim = jobs.claim_dependency_analysis(
        "dependency-test",
        DEPENDENCY_ANALYZER_VERSION,
        now,
        60,
        &[],
    );
    claim.await.unwrap()
}

pub(super) async fn analyze_main(state: &AppState) -> DependencyAnalysisClaim {
    let claim = claim_analysis(state, unix_now()).await;
    let claim = claim.expect("each new main enqueues dependency analysis");
    assert_eq!(claim.head_oid, native_main_oid(state).await);
    analyze_claim_for_tests(state, claim.clone()).await.unwrap();
    claim
}

async fn complete_analysis(state: &AppState, output: AnalyzerOutput) -> String {
    let now = unix_now();
    let claim = claim_analysis(state, now).await.unwrap();
    assert_eq!(claim.head_oid, native_main_oid(state).await);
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
    let identity = (
        "dependency_member",
        "dependency-member",
        "dependency-member@example.com",
    );
    let permissions = RepositoryMemberPermissions::read_only(view("private"));
    add_test_member(state, identity, permissions).await
}

#[tokio::test]
async fn dependency_closure_is_persisted_and_maintainer_only() {
    let state = dependency_fixture().await;
    let member = add_read_only_member(&state).await;
    let owner = bearer_header();
    state
        .get(DEPENDENCIES, &owner)
        .expect_status(StatusCode::NOT_FOUND)
        .await;
    let pending = state.get(CLOSURE, &owner).ok().await;
    assert_eq!(pending["status"], "Pending");
    assert_eq!(pending["matrix"], serde_json::Value::Null);

    let head_oid = complete_analysis(&state, reader_output()).await;
    let owner_result = state.get(CLOSURE, &owner).json().await;
    let member_result = state.get(CLOSURE, &member).json().await;
    assert_eq!(owner_result, member_result);
    assert_eq!(owner_result["status"], "Ready");
    assert_eq!(owner_result["matrix"]["commit_oid"], head_oid);
    assert_eq!(owner_result["matrix"]["total_crossings"], 1);
    state
        .get(CLOSURE, None)
        .expect_status(StatusCode::UNAUTHORIZED)
        .await;
    let outsider = bearer_header_for("dependency_outsider", "dependency-outsider@example.com");
    let outsider = state.get(CLOSURE, &outsider).expect(StatusCode::NOT_FOUND);
    assert!(!outsider.await.to_string().contains("internal/c.ts"));
    assert!(
        claim_analysis(&state, unix_now() + 2).await.is_none(),
        "reading a closure matrix must not enqueue another analysis"
    );

    mutate_test_repo(&state, |repo| repo.collaboration.members.clear()).await;
    state
        .get(CLOSURE, &member)
        .expect_status(StatusCode::NOT_FOUND)
        .await;
}

#[tokio::test]
async fn view_closure_matrix_reports_crossings_between_views() {
    let state = dependency_fixture().await;
    let pending = state.get(CLOSURE, &bearer_header()).ok().await;
    assert_eq!(pending["status"], "Pending");
    assert_eq!(pending["matrix"], serde_json::Value::Null);

    let head_oid = complete_analysis(&state, map_output()).await;
    let ready = state.get(CLOSURE, &bearer_header()).ok().await;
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

const STAND_IN_ANALYZER: &str = r#"#!/bin/sh
for lent; do :; done
here=${0%/*}
if [ -e "$lent/known" ]; then echo "changed files"; else echo "every file"; fi >> "$here/runs"
/bin/cp "$here/learned" "$lent/learned"
/bin/cat "$here/answer"
"#;

fn learned_about_every_file(claim: &DependencyAnalysisClaim) -> Vec<u8> {
    let sources = claim.files.iter().map(|file| SourceContent {
        path: file.path.as_str().trim_start_matches('/').to_owned(),
        content: *file.native.as_ref().unwrap().1.as_bytes(),
        left_out: false,
    });
    let sources = sources.collect::<Vec<_>>();
    let lent = tempfile::tempdir().unwrap();
    let write = |name, bytes| std::fs::write(lent.path().join(name), bytes).unwrap();
    write(SOURCE_CONTENTS_FILE, serde_json::to_vec(&sources).unwrap());
    let memory = FileMemory::open(lent.path()).unwrap();
    for source in &sources {
        let read = memory.findings(&source.path, &[], || Ok::<_, ()>(()));
        read.unwrap();
    }
    memory.save().unwrap();
    std::fs::read(lent.path().join(LEARNED_FINDINGS_FILE)).unwrap()
}

#[tokio::test]
async fn a_failed_check_of_the_changed_files_reads_every_file_before_falling_back() {
    use std::os::unix::fs::PermissionsExt as _;

    let state = dependency_fixture().await;
    let claim = claim_analysis(&state, unix_now()).await.unwrap();
    let mut answer = DependencyGraph::from_analysis(
        &StoredDependencyAnalysis::from_output(&claim.head_oid, map_output()).unwrap(),
    );
    answer.extractor_versions = ExtractorVersions::polyglot_default();
    let scratch = state.data_dir.join("dependency-checks");
    std::fs::create_dir_all(&scratch).unwrap();
    let write = |name, bytes: &[u8]| std::fs::write(scratch.join(name), bytes).unwrap();
    let runs = || std::fs::read_to_string(scratch.join("runs")).unwrap();
    write("learned", &learned_about_every_file(&claim));
    write("answer", &answer.to_bytes().unwrap());
    write("scope-analyzer", STAND_IN_ANALYZER.as_bytes());
    let executable = std::fs::Permissions::from_mode(0o700);
    std::fs::set_permissions(scratch.join("scope-analyzer"), executable).unwrap();
    analyze_claim_for_tests(&state, claim).await.unwrap();
    assert!(runs().starts_with("every file\n"));

    write("answer", b"not a map");
    for (push, known) in [("first", true), ("second", false)] {
        write("runs", b"");
        seed(&state, push, &[("README.md", push)]).await;
        analyze_main(&state).await;

        let ready = state.get(CLOSURE, &bearer_header()).ok().await;
        let matrix = &ready["matrix"];
        assert_eq!(matrix["total_confirmed_edges"], 2, "{push}: {matrix}");
        let gaps = matrix["gaps"].as_array().unwrap();
        assert_eq!(gaps.len(), 1, "{push}: {gaps:?}");
        assert_eq!(gaps[0]["reason"], POLYGLOT_FAILURE_GAP);
        let from_changed = runs().matches("changed files\n").count();
        assert_eq!(from_changed, usize::from(known), "{push}");
    }
}

#[tokio::test]
async fn what_the_reader_learned_about_a_project_is_forgotten_once_it_is_deleted() {
    let state = dependency_fixture().await;
    let project = analyze_main(&state).await.incarnation;
    let cache = &state.dependency_cache;
    cache.keep_file_findings(&project, b"imports of private files".to_vec());
    let housekeeping = async || {
        let (_running, stop) = StopSignal::channel();
        let queue = Queue::default();
        analyze_until_idle(&state, &queue, 0, &stop).await.unwrap();
    };

    housekeeping().await;
    assert!(cache.file_findings(&project).is_some());

    state
        .delete("/v1/repos/owner/repo", &bearer_header())
        .expect_status(StatusCode::OK)
        .await;
    housekeeping().await;
    assert!(cache.file_findings(&project).is_none());
}

mod non_interference;
mod request_diff;
mod viewer_exposure;
