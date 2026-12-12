use super::*;
use crate::workflow_tests::dependencies::{analyze_main, claim_analysis};
use serde_json::Value;

const A: &[u8] = b"import { value } from './b';\nexport const shown = value;\n";
const B: &[u8] = b"import { secret } from '../secret/c';\nexport const value = secret;\n";
const C: &[u8] = b"export const secret = 42;\n";
const A_DIRECT: &[u8] = b"import { secret } from '../secret/c';\nexport const shown = secret;\n";

impl Native {
    async fn dependency_file(&self, view: Option<&str>, path: &str, bearer: &str) -> Value {
        let route = match view {
            Some(view) => routes::repo_view_dependency_file(TEST_REPO_OWNER, TEST_REPO_NAME, view),
            None => routes::repo_dependency_file(TEST_REPO_OWNER, TEST_REPO_NAME),
        };
        let uri = format!("{route}?path={path}");
        self.json_ok("GET", &uri, bearer, None).await
    }
}

fn keys<'a>(file: &'a Value, direction: &str) -> Vec<&'a str> {
    let neighbors = file["file"][direction].as_array().unwrap().iter();
    neighbors
        .map(|neighbor| neighbor["key"].as_str().unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_main_writes_enqueue_dependency_analysis_of_each_new_main() {
    let native = native().await;
    let files = [("/src/a.ts", A), ("/src/b.ts", B), ("/secret/c.ts", C)];
    native.push_files("private", &owner(), &files).await;
    let main_oid = native_main_oid(&native.state).await;
    let claim = analyze_main(&native.state).await;
    assert!(claim.files.iter().all(|file| file.native.is_some()));

    let full = native.dependency_file(None, "src/b.ts", &owner()).await;
    assert_eq!(full["status"], "Ready", "{full}");
    assert_eq!(full["commit_oid"], main_oid);
    assert_eq!(keys(&full, "direct_dependencies"), ["secret/c.ts"]);
    assert_eq!(keys(&full, "direct_dependents"), ["src/a.ts"]);

    let public = native
        .dependency_file(Some("public"), "src/b.ts", &member())
        .await;
    assert_eq!(public["status"], "Ready", "{public}");
    assert_eq!(keys(&public, "direct_dependents"), ["src/a.ts"]);
    assert!(!public.to_string().contains("secret/c.ts"), "{public}");
    assert!(claim_analysis(&native.state, unix_now()).await.is_none());

    native
        .push_files("private", &owner(), &[("/src/a.ts", A_DIRECT)])
        .await;
    assert_ne!(native_main_oid(&native.state).await, main_oid);
    analyze_main(&native.state).await;
    let moved = native.dependency_file(None, "secret/c.ts", &owner()).await;
    assert_eq!(keys(&moved, "direct_dependents"), ["src/a.ts", "src/b.ts"]);
}
