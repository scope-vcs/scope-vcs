use super::*;

const TERMINAL: &str = "Dependency diff cannot analyze this request.";
const B_PLAIN: &[u8] = b"export const value = 1;\n";
const D: &[u8] = b"export const d = 4;\n";
const A_BASE: &[u8] = b"import { value } from './b';\nexport const one = 1;\nexport const two = 2;\nexport const three = 3;\nexport const shown = value;\n";
const A_REQUEST: &[u8] = b"export const value = 0;\nexport const one = 1;\nexport const two = 2;\nexport const three = 3;\nexport const shown = value;\n";
const A_MAIN: &[u8] = b"import { value } from './b';\nexport const one = 1;\nexport const two = 2;\nexport const three = 3;\nexport const shown = value;\nimport { d } from './d';\nexport const dd = d;\n";
const A_CONFLICT_REQUEST: &[u8] = b"import { value } from './b';\nexport const one = 11;\nexport const two = 2;\nexport const three = 3;\nexport const shown = value;\nimport { d } from './d';\nexport const dd = d;\n";
const A_CONFLICT_MAIN: &[u8] = b"import { value } from './b';\nexport const one = 111;\nexport const two = 2;\nexport const three = 3;\nexport const shown = value;\nimport { d } from './d';\nexport const dd = d;\n";
const X_PARENT: &[u8] = b"export const x = 1;\n";
const X_MAIN: &[u8] = b"import { value } from './b';\nexport const x = value;\n";
const Y_CHILD: &[u8] = b"import { x } from './x';\nexport const y = x;\n";

impl Native {
    async fn push_main(&self, files: &[(&str, &[u8])]) -> String {
        let ops = files.iter().map(|(path, bytes)| upsert(path, bytes));
        let uploads = files.iter().map(|(_, bytes)| upload(bytes)).collect();
        self.push("private", &owner(), &ops.collect::<Vec<_>>(), uploads)
            .await;
        self.main_oid().await
    }

    async fn reclassify(&self, rules: &[(&str, &str)]) {
        let rules = rules
            .iter()
            .map(|(path, zone_name)| RepoConfigFileRule {
                path: (*path).to_string(),
                zone: zone(zone_name),
            })
            .collect::<Vec<_>>();
        self.state
            .metadata
            .repositories()
            .mutate_repository_for_tests(TEST_REPO_ID, move |repo| {
                repo.repo_config.files.rules = rules;
                repo.bump_content_version();
            })
            .await
            .unwrap();
    }

    async fn diff_ready(&self, request_id: &str) -> Value {
        let (status, body) = self.request_diff(request_id, &owner()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["status"], "Ready", "{body}");
        body["diff"].clone()
    }

    async fn diff_failure(&self, request_id: &str) -> Value {
        let (status, body) = self.request_diff(request_id, &owner()).await;
        assert_eq!(
            (status, &body["status"]),
            (StatusCode::OK, &json!("Failed"))
        );
        body["error"].clone()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_reclassified_files_stay_analyzed_before_the_zone_rebuild() {
    let native = native().await;
    let main_oid = native.seed_sources().await;
    native.analyze_main().await;
    native
        .reclassify(&[("/secret/**", "private"), ("/src/b.ts", "private")])
        .await;
    let tightened = native
        .claim()
        .await
        .expect("policy change enqueues native main");
    assert_eq!(tightened.head_oid, main_oid);
    let stored = |claim: &DependencyAnalysisClaim, path: &str| {
        let file = claim.files.iter().find(|file| file.path.as_str() == path);
        file.and_then(|file| file.native.clone())
            .map(|(zone, _)| zone)
    };
    assert_eq!(stored(&tightened, "/src/b.ts"), Some(zone("public")));
    analyze_claim_for_tests(&native.state, tightened)
        .await
        .unwrap();
    let full = native.dependency_file(None, "src/b.ts", &owner()).await;
    assert_eq!(full["status"], "Ready", "{full}");
    assert_eq!(keys(&full["file"]["direct_dependencies"]), ["secret/c.ts"]);
    assert_eq!(keys(&full["file"]["direct_dependents"]), ["src/a.ts"]);
    let route = routes::repo_view_dependency_file(TEST_REPO_OWNER, TEST_REPO_NAME, "public");
    let (status, hidden) = native
        .json("GET", &format!("{route}?path=src/b.ts"), &member(), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{hidden}");
    let public = native
        .dependency_file(Some("public"), "src/a.ts", &member())
        .await;
    assert_eq!(public["status"], "Ready", "{public}");
    assert!(!public.to_string().contains("src/b.ts"), "{public}");

    native.reclassify(&[]).await;
    let loosened = native
        .claim()
        .await
        .expect("policy change enqueues native main");
    assert_eq!(stored(&loosened, "/secret/c.ts"), Some(zone("private")));
    analyze_claim_for_tests(&native.state, loosened)
        .await
        .unwrap();
    let public = native
        .dependency_file(Some("public"), "secret/c.ts", &member())
        .await;
    assert_eq!(public["status"], "Ready", "{public}");
    assert_eq!(keys(&public["file"]["direct_dependents"]), ["src/b.ts"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_view_request_diffs_merge_onto_a_moved_main() {
    let native = native().await;
    native
        .push_main(&[
            ("/src/a.ts", A_BASE),
            ("/src/b.ts", B_PLAIN),
            ("/src/d.ts", D),
        ])
        .await;
    native.analyze_main().await;
    let public = ("public", member());
    let public = (public.0, public.1.as_str());
    let clean = native
        .start_request_id(&member(), "deps-clean", "public")
        .await;
    native
        .revise_files(public, &clean, &[("/src/a.ts", A_REQUEST)])
        .await;
    let conflicted = native
        .start_request_id(&member(), "deps-conflict", "public")
        .await;
    native
        .revise_files(public, &conflicted, &[("/src/a.ts", A_CONFLICT_REQUEST)])
        .await;

    native.submit(&member(), &clean).await;
    native.submit(&member(), &conflicted).await;
    let moved = native.push_main(&[("/src/a.ts", A_MAIN)]).await;
    native.analyze_main().await;
    let diff = native.diff_ready(&clean).await;
    assert_eq!(diff["base_commit_oid"], moved);
    assert_eq!(edges(&diff["removed_edges"]), [("src/a.ts", "src/b.ts")]);
    assert!(edges(&diff["added_edges"]).is_empty(), "{diff}");

    native.push_main(&[("/src/a.ts", A_CONFLICT_MAIN)]).await;
    assert_eq!(native.diff_failure(&conflicted).await, TERMINAL);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_retargeted_view_stack_keeps_post_merge_main_edits() {
    let native = native().await;
    native.seed_sources().await;
    native.analyze_main().await;
    let author = ("public", owner());
    let author = (author.0, author.1.as_str());
    let parent = native
        .start_request_id(&owner(), "deps-parent", "public")
        .await;
    let parent_revision = native
        .revise_files(author, &parent, &[("/src/x.ts", X_PARENT)])
        .await;
    native.submit(&owner(), &parent).await;
    let base = json!({
        "kind": "request",
        "request_id": parent,
        "revision_id": parent_revision.revision_id,
        "head_oid": parent_revision.head_oid,
    });
    let child = native
        .start_with(
            &owner(),
            json!({"name": "deps-child", "view": "public", "base": base}),
        )
        .await;
    native
        .revise_files(author, &child, &[("/src/y.ts", Y_CHILD)])
        .await;
    let stacked = native.diff_ready(&child).await;
    assert_eq!(edges(&stacked["added_edges"]), [("src/y.ts", "src/x.ts")]);

    let (status, merged) = native.merge_request(&parent).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    let main_oid = native.push_main(&[("/src/x.ts", X_MAIN)]).await;
    let diff = native.diff_ready(&child).await;
    assert_eq!(diff["base_commit_oid"], main_oid, "{diff}");
    assert_eq!(edges(&diff["added_edges"]), [("src/y.ts", "src/x.ts")]);
    assert!(edges(&diff["removed_edges"]).is_empty(), "{diff}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_full_request_on_a_stale_base_ignores_the_retained_main_graph() {
    let native = native().await;
    native.seed_sources().await;
    native.analyze_main().await;
    let author = ("private", owner());
    let author = (author.0, author.1.as_str());
    let request = native
        .start_request_id(&owner(), "deps-stale", "private")
        .await;
    native.push_main(&[("/src/b.ts", B_PLAIN)]).await;
    native
        .revise_files(author, &request, &[("/src/e.ts", D)])
        .await;
    native.push_main(&[("/src/d.ts", D)]).await;

    let diff = native.diff_ready(&request).await;
    assert!(edges(&diff["removed_edges"]).is_empty(), "{diff}");
    assert!(edges(&diff["added_edges"]).is_empty(), "{diff}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_request_diff_with_a_purged_object_fails_terminally() {
    let native = native().await;
    native.seed_sources().await;
    let request = native
        .start_request_id(&owner(), "deps-purged", "private")
        .await;
    native
        .revise_files(
            ("private", &owner()),
            &request,
            &[("/src/leak.ts", LEAK), ("/src/a.ts", A_LEAK)],
        )
        .await;
    native
        .state
        .metadata
        .admin()
        .execute_for_tests(&format!(
            "DELETE FROM scope_vcs_objects WHERE repo_id = '{TEST_REPO_ID}' AND object_id = '{}'",
            blob_id(LEAK).to_hex()
        ))
        .await
        .unwrap();
    assert_eq!(native.diff_failure(&request).await, TERMINAL);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_view_request_landed_onto_an_empty_main_diffs_cleanly() {
    let native = native().await;
    let request = native
        .start_request_id(&member(), "deps-first", "public")
        .await;
    native
        .revise_files(
            ("public", &member()),
            &request,
            &[("/src/a.ts", A), ("/src/b.ts", B_PLAIN)],
        )
        .await;
    native.submit(&member(), &request).await;
    let (status, merged) = native.merge_request(&request).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    let diff = native.diff_ready(&request).await;
    let empty = scope_vcs::native_empty_main_oid(&native.incarnation().await);
    assert_eq!(diff["base_commit_oid"], empty);
    assert_eq!(edges(&diff["added_edges"]), [("src/a.ts", "src/b.ts")]);
}
