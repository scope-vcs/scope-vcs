use super::*;
use crate::dependency_analysis::analyze_claim_for_tests;
use scope_domain::dependency_analysis::DEPENDENCY_ANALYZER_VERSION;
use scope_postgres::db::DependencyAnalysisClaim;
use serde_json::{Value, json};

mod hardening;

const A: &[u8] = b"import { value } from './b';\nexport const shown = value;\n";
const B: &[u8] = b"import { secret } from '../secret/c';\nexport const value = secret;\n";
const C: &[u8] = b"export const secret = 42;\n";
const LEAK: &[u8] = b"import { secret } from '../secret/c';\nexport const leaked = secret;\n";
const A_LEAK: &[u8] = b"import { leaked } from './leak';\nexport const shown = leaked;\n";
const A_DIRECT: &[u8] = b"import { secret } from '../secret/c';\nexport const shown = secret;\n";

impl Native {
    async fn seed_sources(&self) -> String {
        let files = [("/src/a.ts", A), ("/src/b.ts", B), ("/secret/c.ts", C)];
        let ops = files.iter().map(|(path, bytes)| upsert(path, bytes));
        let uploads = files.iter().map(|(_, bytes)| upload(bytes)).collect();
        self.push("private", &owner(), &ops.collect::<Vec<_>>(), uploads)
            .await;
        self.main_oid().await
    }

    async fn main_oid(&self) -> String {
        let store = self.state.metadata.native_vcs();
        store
            .main_state(TEST_REPO_ID)
            .await
            .unwrap()
            .unwrap()
            .main_oid
    }

    async fn claim(&self) -> Option<DependencyAnalysisClaim> {
        self.state
            .metadata
            .jobs()
            .claim_dependency_analysis("native-deps", DEPENDENCY_ANALYZER_VERSION, unix_now(), 60)
            .await
            .unwrap()
    }

    async fn analyze_main(&self) {
        let claim = self.claim().await.expect("native main enqueues analysis");
        assert!(claim.main_packs.is_empty());
        assert!(claim.files.iter().all(|file| file.native.is_some()));
        assert_eq!(claim.head_oid, self.main_oid().await);
        analyze_claim_for_tests(&self.state, claim).await.unwrap();
    }

    async fn dependency_file(&self, view: Option<&str>, path: &str, bearer: &str) -> Value {
        let route = match view {
            Some(view) => routes::repo_view_dependency_file(TEST_REPO_OWNER, TEST_REPO_NAME, view),
            None => routes::repo_dependency_file(TEST_REPO_OWNER, TEST_REPO_NAME),
        };
        let (status, body) = self
            .json("GET", &format!("{route}?path={path}"), bearer, None)
            .await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        body
    }

    async fn request_diff(&self, request_id: &str, bearer: &str) -> (StatusCode, Value) {
        let uri = routes::repo_request_dependencies(TEST_REPO_OWNER, TEST_REPO_NAME, request_id);
        self.json("GET", &uri, bearer, None).await
    }
}

fn keys(neighbors: &Value) -> Vec<&str> {
    neighbors
        .as_array()
        .unwrap()
        .iter()
        .map(|neighbor| neighbor["key"].as_str().unwrap())
        .collect()
}

fn edges(edges: &Value) -> Vec<(&str, &str)> {
    edges
        .as_array()
        .unwrap()
        .iter()
        .map(|edge| {
            (
                edge["source_key"].as_str().unwrap(),
                edge["target_key"].as_str().unwrap(),
            )
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_main_writes_analyze_dependencies_and_isolate_views() {
    let native = native().await;
    let main_oid = native.seed_sources().await;
    native.analyze_main().await;

    let full = native.dependency_file(None, "src/b.ts", &owner()).await;
    assert_eq!(full["status"], "Ready", "{full}");
    assert_eq!(full["commit_oid"], main_oid);
    assert_eq!(keys(&full["file"]["direct_dependencies"]), ["secret/c.ts"]);
    assert_eq!(keys(&full["file"]["direct_dependents"]), ["src/a.ts"]);

    let public = native
        .dependency_file(Some("public"), "src/b.ts", &member())
        .await;
    assert_eq!(public["status"], "Ready", "{public}");
    assert_eq!(keys(&public["file"]["direct_dependents"]), ["src/a.ts"]);
    assert!(!public.to_string().contains("secret/c.ts"), "{public}");
    let route = routes::repo_view_dependency_file(TEST_REPO_OWNER, TEST_REPO_NAME, "public");
    let (status, hidden) = native
        .json("GET", &format!("{route}?path=secret/c.ts"), &member(), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{hidden}");
    assert!(native.claim().await.is_none());

    native
        .push(
            "private",
            &owner(),
            &[upsert("/src/a.ts", A_DIRECT)],
            vec![upload(A_DIRECT)],
        )
        .await;
    assert_ne!(native.main_oid().await, main_oid);
    native.analyze_main().await;
    let moved = native.dependency_file(None, "secret/c.ts", &owner()).await;
    assert_eq!(
        keys(&moved["file"]["direct_dependents"]),
        ["src/a.ts", "src/b.ts"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_backfill_enqueues_main_without_a_current_graph() {
    let native = native().await;
    native.seed_sources().await;
    native
        .state
        .metadata
        .admin()
        .execute_for_tests("DELETE FROM scope_dependency_analysis_jobs")
        .await
        .unwrap();
    assert!(native.claim().await.is_none());
    let jobs = native.state.metadata.jobs();
    let backfill =
        || jobs.enqueue_dependency_analysis_backfill(DEPENDENCY_ANALYZER_VERSION, unix_now(), 10);
    assert_eq!(backfill().await.unwrap(), 1);
    native.analyze_main().await;
    assert_eq!(backfill().await.unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_request_dependency_diffs_compare_full_and_view_requests() {
    let native = native().await;
    let main_oid = native.seed_sources().await;
    native.analyze_main().await;

    let full = native
        .start_request_id(&owner(), "deps-full", "private")
        .await;
    let (status, pending) = native.request_diff(&full, &owner()).await;
    assert_eq!(
        (status, &pending["status"]),
        (StatusCode::OK, &json!("Pending"))
    );
    native
        .revise_files(
            ("private", &owner()),
            &full,
            &[("/src/leak.ts", LEAK), ("/src/a.ts", A_LEAK)],
        )
        .await;
    let (status, ready) = native.request_diff(&full, &owner()).await;
    assert_eq!(status, StatusCode::OK, "{ready}");
    assert_eq!(ready["status"], "Ready", "{ready}");
    let diff = &ready["diff"];
    assert_eq!(diff["base_commit_oid"], main_oid);
    assert_eq!(
        edges(&diff["added_edges"]),
        [("src/a.ts", "src/leak.ts"), ("src/leak.ts", "secret/c.ts")]
    );
    assert_eq!(edges(&diff["removed_edges"]), [("src/a.ts", "src/b.ts")]);

    let view = native
        .start_request_id(&member(), "deps-view", "public")
        .await;
    native
        .revise_files(("public", &member()), &view, &[("/src/a.ts", A_DIRECT)])
        .await;
    native.submit(&member(), &view).await;
    let (status, ready) = native.request_diff(&view, &owner()).await;
    assert_eq!(status, StatusCode::OK, "{ready}");
    assert_eq!(ready["status"], "Ready", "{ready}");
    let diff = &ready["diff"];
    assert_eq!(diff["base_commit_oid"], main_oid);
    assert_eq!(edges(&diff["added_edges"]), [("src/a.ts", "secret/c.ts")]);
    assert_eq!(edges(&diff["removed_edges"]), [("src/a.ts", "src/b.ts")]);
    let (status, merged) = native.merge_request(&view).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_ne!(native.main_oid().await, main_oid);
    let (status, landed) = native.request_diff(&view, &owner()).await;
    assert_eq!(status, StatusCode::OK, "{landed}");
    assert_eq!(landed["diff"]["base_commit_oid"], main_oid, "{landed}");
    assert_eq!(landed["diff"]["added_edges"], ready["diff"]["added_edges"]);
    assert_eq!(
        landed["diff"]["removed_edges"],
        ready["diff"]["removed_edges"]
    );
    let (status, denied) = native.request_diff(&view, &member()).await;
    assert_ne!(status, StatusCode::OK, "{denied}");
    assert!(!denied.to_string().contains("secret/c.ts"), "{denied}");
}
