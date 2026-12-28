use super::*;

use crate::{
    background_work::StopSignal, dependency_analysis::diff_new_revisions, vcs::SlabReads,
    workflow_tests::requests::start_private_request,
};
use scope_storage::{BackendError, MultipartUpload, ObjectBackend, RemoteReader, UploadedPart};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};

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

fn restarted_without_scratch(state: &AppState) -> AppState {
    let mut restarted = state.clone();
    restarted.dependency_cache = Arc::default();
    restarted.data_dir = Arc::new(state.data_dir.join("missing\0"));
    restarted
}

async fn finish_diffs_early(state: &AppState) {
    let (_running, stop) = StopSignal::channel();
    let limit = Duration::from_secs(5);
    diff_new_revisions(state, limit, stop).await.unwrap();
}

struct CountedReads {
    objects: Arc<dyn ObjectBackend>,
    keys: Arc<Mutex<Vec<String>>>,
    broken: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl ObjectBackend for CountedReads {
    async fn put(&self, key: &str, bytes: axum::body::Bytes) -> Result<(), BackendError> {
        self.objects.put(key, bytes).await
    }

    async fn begin(&self, key: &str) -> Result<MultipartUpload, BackendError> {
        self.objects.begin(key).await
    }

    async fn upload_part(
        &self,
        upload: &MultipartUpload,
        part_number: i32,
        bytes: axum::body::Bytes,
    ) -> Result<UploadedPart, BackendError> {
        self.objects.upload_part(upload, part_number, bytes).await
    }

    async fn complete(
        &self,
        upload: MultipartUpload,
        parts: Vec<UploadedPart>,
    ) -> Result<(), BackendError> {
        self.objects.complete(upload, parts).await
    }

    async fn abort(&self, upload: MultipartUpload) -> Result<(), BackendError> {
        self.objects.abort(upload).await
    }

    async fn abort_incomplete(&self, key: &str) -> Result<(), BackendError> {
        self.objects.abort_incomplete(key).await
    }

    async fn read(&self, key: &str) -> Result<RemoteReader, BackendError> {
        let earlier_reads = {
            let mut keys = self.keys.lock().unwrap();
            keys.push(key.to_owned());
            keys.len() - 1
        };
        match self.broken.load(Relaxed) {
            true if earlier_reads == 0 => std::future::pending().await,
            true => Err(BackendError::new("storage is broken")),
            false => self.objects.read(key).await,
        }
    }

    async fn delete(&self, key: &str) -> Result<(), BackendError> {
        self.objects.delete(key).await
    }
}

async fn counted_reads_fixture() -> (Native, Arc<Mutex<Vec<String>>>, Arc<AtomicBool>) {
    let mut state = request_fixture().await.state;
    let (keys, broken) = <(Arc<Mutex<Vec<String>>>, Arc<AtomicBool>)>::default();
    state.object_backend = Arc::new(CountedReads {
        objects: state.object_backend.clone(),
        keys: keys.clone(),
        broken: broken.clone(),
    });
    state.slab_reads = Arc::new(SlabReads::with_memory(false, 0));
    (Native::of(state), keys, broken)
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
    let request_id = start_private_request(state, REQUEST_NAME, None).await;
    let owner = bearer_header();
    let uri = diff_uri(&request_id);
    let before_push = state.get(&uri, &owner).ok().await;
    assert_eq!(before_push["status"], "Pending", "{before_push}");
    assert_eq!(before_push["diff"], serde_json::Value::Null);

    let head_oid = push_leaking_revision(&native, &request_id).await;
    let read = |state: &AppState| state.get(&uri, &owner).ok();
    let read_stored = || {
        let restarted = restarted_without_scratch(state);
        let uri = uri.clone();
        let owner = owner.clone();
        async move { restarted.get(&uri, &owner).ok().await }
    };
    assert_eq!(read_stored().await["status"], "Failed");
    finish_diffs_early(&restarted_without_scratch(state)).await;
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

    assert_eq!(read_stored().await, ready);
    seed(state, "move main", &[("src/other.ts", "export {};\n")]).await;
    assert_eq!(read_stored().await, ready);
    set_test_file_zones(state, &[]).await;
    assert_eq!(read_stored().await["status"], "Failed");
    let relabeled = read(state).await;
    assert_eq!(finding_pairs(&relabeled["diff"]["new_crossings"]), []);
    let next = native
        .revise_files(("private", &owner), &request_id, &[("/src/a.ts", A_SECRET)])
        .await;
    assert_eq!(read_stored().await["status"], "Failed");
    finish_diffs_early(state).await;
    let updated = read_stored().await;
    assert_eq!(updated["diff"]["head_commit_oid"], next.head_oid);
    let (status, merged) = native.submit_and_merge(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(read_stored().await, updated);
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn request_dependency_diff_says_it_is_incomplete_until_the_map_recovers() {
    let native = request_fixture().await;
    let state = &native.state;
    let mut fell_back = map_output();
    fell_back.gaps.push(DependencyGap {
        path: ".".into(),
        reason: POLYGLOT_FAILURE_GAP.into(),
    });
    complete_analysis(state, fell_back).await;
    let request_id = start_private_request(state, REQUEST_NAME, None).await;
    push_leaking_revision(&native, &request_id).await;
    let uri = diff_uri(&request_id);
    let owner = bearer_header();

    finish_diffs_early(state).await;
    let unsaved = restarted_without_scratch(state)
        .get(&uri, &owner)
        .ok()
        .await;
    assert_eq!(unsaved["status"], "Failed", "{unsaved}");
    let incomplete = state.get(&uri, &owner).ok().await;
    assert_eq!(incomplete["status"], "Ready");
    assert!(incomplete["error"].is_string(), "{incomplete}");
    assert_eq!(
        finding_pairs(&incomplete["diff"]["new_crossings"]),
        [("src/leak.ts".into(), "internal/c.ts".into())]
    );

    seed(state, "move main", &[("src/other.ts", "export {};\n")]).await;
    let recovered = state.get(&uri, &owner).ok().await;
    assert_eq!(recovered["error"], serde_json::Value::Null);
    assert_eq!(
        recovered["diff"]["new_crossings"],
        incomplete["diff"]["new_crossings"]
    );
    let reused = restarted_without_scratch(state)
        .get(&uri, &owner)
        .ok()
        .await;
    assert_eq!(reused, recovered);
}

fn padded(text: &str) -> String {
    format!("{text}{}", " \n".repeat(2 * 1024 * 1024))
}

async fn revised_diff(native: &Native, name: &str, files: &[(&str, &str)]) -> serde_json::Value {
    let request_id = start_private_request(&native.state, name, None).await;
    let files = files
        .iter()
        .map(|(path, text)| (*path, text.as_bytes()))
        .collect::<Vec<_>>();
    native
        .revise_files(("private", &owner()), &request_id, &files)
        .await;
    native
        .state
        .get(diff_uri(&request_id), &bearer_header())
        .ok()
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_oversized_source_or_settings_file_on_either_side_refuses_the_diff() {
    let leak = std::str::from_utf8(LEAK).unwrap();
    let alias = "import { secret } from '@int/c';\nexport const leaked = secret;\n";
    let settings =
        "{\"compilerOptions\":{\"baseUrl\":\".\",\"paths\":{\"@int/*\":[\"internal/*\"]}}}\n";
    let extends = "{\"extends\":\"./base.json\"}\n";
    let (large_leak, large_settings) = (padded(leak), padded(settings));
    let (leak_path, alias_path) = ("/src/leak.ts", "/src/alias.ts");
    for (main, requests) in [
        (
            vec![("src/leak.ts", leak), ("tsconfig.json", settings)],
            vec![
                vec![(leak_path, large_leak.as_str())],
                vec![("/tsconfig.json", &large_settings), (alias_path, alias)],
                vec![
                    ("/tsconfig.json", extends),
                    ("/base.json", &large_settings),
                    (alias_path, alias),
                ],
            ],
        ),
        (
            vec![("src/leak.ts", large_leak.as_str())],
            vec![
                vec![(leak_path, leak)],
                vec![("/src/renamed.ts", &large_leak)],
            ],
        ),
        (
            vec![("tsconfig.json", large_settings.as_str())],
            vec![
                vec![(alias_path, alias)],
                vec![("/tsconfig.json", settings)],
            ],
        ),
        (
            vec![("tsconfig.json", extends), ("base.json", &large_settings)],
            vec![vec![(alias_path, alias)]],
        ),
    ] {
        let state = configured_state(internal_private_config()).await;
        seed(
            &state,
            "size limit",
            &[&main[..], &[("internal/c.ts", C)]].concat(),
        )
        .await;
        let native = Native::of(state);
        for (index, files) in requests.iter().enumerate() {
            let diff = revised_diff(&native, &format!("size-{index}"), files).await;
            let paths = files.iter().map(|(path, _)| path).collect::<Vec<_>>();
            assert_eq!(diff["status"], "Failed", "{paths:?}: {}", diff["error"]);
            assert!(diff["diff"].is_null(), "{paths:?}");
        }
    }

    let native = request_fixture().await;
    let author = owner();
    let parent_id = start_private_request(&native.state, "parent", None).await;
    let parent_files = [
        ("/tsconfig.json", extends.as_bytes()),
        ("/base.json", large_settings.as_bytes()),
    ];
    let parent = native
        .revise_files(("private", &author), &parent_id, &parent_files)
        .await;
    native.submit(&author, &parent_id).await;
    let child_id = native.start_stacked(&parent_id, &parent, "child").await;
    let [settings_file, base_file] = parent_files;
    let child_files = [settings_file, base_file, (alias_path, alias.as_bytes())];
    native
        .revise_files(("private", &author), &child_id, &child_files)
        .await;
    let uri = diff_uri(&child_id);
    let stacked = native.state.get(&uri, &author).ok().await;
    assert_eq!(stacked["status"], "Failed", "{stacked}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_source_that_only_passes_the_size_limit_after_merging_refuses_the_diff() {
    let native = request_fixture().await;
    let state = &native.state;
    let base = (0..370_000)
        .map(|line| format!("// {line:06}\n"))
        .collect::<String>();
    seed(state, "large source", &[("src/a.ts", &base)]).await;
    let author = owner();
    let request_id = start_public_view_request(state, &author).await;
    let revised = format!(
        "import '../internal/c';\n{}{base}",
        "// more\n".repeat(30_000)
    );
    native
        .revise_files(
            ("public", &author),
            &request_id,
            &[("/src/a.ts", revised.as_bytes())],
        )
        .await;
    let uri = diff_uri(&request_id);
    let before = state.get(&uri, &author).ok().await;
    assert_eq!(
        finding_pairs(&before["diff"]["new_crossings"]),
        [("src/a.ts".into(), "internal/c.ts".into())]
    );

    let grown = format!("{base}{}", "// tail\n".repeat(40_000));
    assert!(revised.len().max(grown.len()) < 4 * 1024 * 1024);
    seed(state, "grow main", &[("src/a.ts", &grown)]).await;
    let after = state.get(&uri, &author).ok().await;
    assert_eq!(after["status"], "Failed", "{}", after["error"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_oversized_data_file_leaves_the_diff_of_the_code_intact() {
    let state = configured_state(internal_private_config()).await;
    let data = padded("[]");
    seed(
        &state,
        "large data",
        &[("src/data.json", &data), ("internal/c.ts", C)],
    )
    .await;
    let native = Native::of(state);
    let leak = std::str::from_utf8(LEAK).unwrap();
    for (name, files) in [
        ("untouched", vec![("/src/leak.ts", leak)]),
        (
            "replaced",
            vec![("/src/leak.ts", leak), ("/src/data.json", "[1]")],
        ),
        (
            "added",
            vec![("/src/leak.ts", leak), ("/docs/index.html", &data)],
        ),
    ] {
        let diff = revised_diff(&native, name, &files).await;
        assert_eq!(diff["status"], "Ready", "{name}: {}", diff["error"]);
        assert_eq!(
            finding_pairs(&diff["diff"]["new_crossings"]),
            [("src/leak.ts".into(), "internal/c.ts".into())],
            "{name}"
        );
    }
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
    finish_diffs_early(state).await;
    let (status, denied) = state.get(diff_uri(&request_id), &author).bytes().await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(!String::from_utf8_lossy(&denied).contains("internal/c.ts"));
    let read = || state.get(diff_uri(&request_id), &bearer_header()).ok();
    let read_stored = || {
        let restarted = restarted_without_scratch(state);
        let uri = diff_uri(&request_id);
        async move { restarted.get(uri, &bearer_header()).ok().await }
    };
    assert_eq!(read_stored().await, read().await);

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
    assert_eq!(read_stored().await["status"], "Failed");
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dependency_checks_read_each_stored_object_once() {
    let (native, keys, _) = counted_reads_fixture().await;
    let owner = bearer_header();
    for name in ["one", "two"] {
        let source = format!("{A}// {}\n", name.repeat(100 * 1024));
        let path = format!("/src/{name}.ts");
        let files = [(path.as_str(), source.as_bytes())];
        native.push_files("private", &owner, &files).await;
    }
    let distinct_reads = || {
        let mut read = std::mem::take(&mut *keys.lock().unwrap());
        let reads = read.len();
        read.sort();
        read.dedup();
        (reads, read.len())
    };
    let state = &native.state;
    let request_id = start_private_request(state, REQUEST_NAME, None).await;
    push_leaking_revision(&native, &request_id).await;
    distinct_reads();
    let without_main_graph = state.get(diff_uri(&request_id), &owner).ok().await;
    assert_eq!(without_main_graph["status"], "Ready");
    assert_eq!(distinct_reads(), (2, 2));

    analyze_main(state).await;
    assert_eq!(distinct_reads(), (2, 2));
    let next = [("/src/a.ts", A_SECRET)];
    native
        .revise_files(("private", &owner), &request_id, &next)
        .await;
    distinct_reads();
    finish_diffs_early(state).await;
    assert_eq!(distinct_reads(), (2, 2));
    let opened = state.get(diff_uri(&request_id), &owner).ok().await;
    assert_eq!(opened["status"], "Ready");
    assert_eq!(distinct_reads(), (0, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn twenty_broken_newer_checks_do_not_hold_back_an_older_one() {
    let (native, reads, broken) = counted_reads_fixture().await;
    let state = &native.state;
    let owner = bearer_header();
    let older = start_private_request(state, REQUEST_NAME, None).await;
    push_leaking_revision(&native, &older).await;
    let stored = format!("{A}// {}\n", "stored apart".repeat(30 * 1024));
    let mut newest = String::new();
    for number in 0..20 {
        newest = start_private_request(state, &format!("newer-{number}"), None).await;
        let files = [("/src/a.ts", stored.as_bytes())];
        native
            .revise_files(("private", &owner), &newest, &files)
            .await;
    }
    let order = format!(
        "UPDATE scope_requests SET pushed_at_unix = pushed_at_unix
         + CASE id WHEN '{older}' THEN -60 WHEN '{newest}' THEN 60 ELSE 0 END"
    );
    let admin = state.metadata.admin();
    admin.execute_for_tests(&order).await.unwrap();
    reads.lock().unwrap().clear();
    broken.store(true, Relaxed);
    finish_diffs_early(state).await;
    assert_eq!(reads.lock().unwrap().len(), 20);
    let restarted = restarted_without_scratch(state);
    let finished = restarted.get(diff_uri(&older), &owner).ok().await;
    assert_eq!(finished["status"], "Ready", "{finished}");

    finish_diffs_early(state).await;
    assert_eq!(reads.lock().unwrap().len(), 20);
    broken.store(false, Relaxed);
    let open = state.get(diff_uri(&newest), &owner).ok();
    let opened = tokio::time::timeout(Duration::from_secs(5), open).await;
    assert_eq!(opened.unwrap()["status"], "Ready");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn early_checks_retry_less_often_then_stop_until_a_push_or_new_extractor() {
    let native = request_fixture().await;
    let state = &native.state;
    let request_id = start_private_request(state, REQUEST_NAME, None).await;
    push_leaking_revision(&native, &request_id).await;
    let jobs = &state.metadata.jobs();
    let claimed = |versions: &'static str, now: u64| async move {
        let claim = jobs.claim_request_dependency_diff(versions, 0, now).await;
        claim.unwrap().is_some()
    };
    let mut now = 2_000_000_000;
    for delay in [60, 120, 240, 480] {
        assert!(claimed("one", now).await);
        assert!(!claimed("one", now + delay - 1).await);
        now += delay;
    }
    assert!(claimed("one", now).await);
    assert!(!claimed("one", now + 7 * 24 * 60 * 60).await);
    assert!(claimed("two", now).await);
    let next = [("/src/a.ts", A_SECRET)];
    native
        .revise_files(("private", &bearer_header()), &request_id, &next)
        .await;
    assert!(claimed("two", now).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn overlapping_servers_never_claim_the_same_early_check() {
    let native = request_fixture().await;
    let state = &native.state;
    let request_id = start_private_request(state, REQUEST_NAME, None).await;
    push_leaking_revision(&native, &request_id).await;
    for round in 0..20 {
        let servers = (0..4).map(|_| {
            let jobs = state.metadata.jobs();
            tokio::spawn(async move {
                let versions = format!("round {round}");
                jobs.claim_request_dependency_diff(&versions, 0, 2_000_000_000)
                    .await
                    .unwrap()
            })
        });
        let claims = futures_util::future::join_all(servers).await;
        let claimed = claims
            .into_iter()
            .filter(|claim| claim.as_ref().unwrap().is_some());
        assert_eq!(claimed.count(), 1, "round {round}");
    }
}
