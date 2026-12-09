use super::*;
use serde_json::{Value, json};

const MIXED: &str = "Rotate the launch key";
const PUBLIC: &str = "Document the guide";
const PROJECTED: &str = "Projected public update";
const OWNER: &str = "owner <owner@users.noreply.scopevcs.com>";
const MEMBER: &str = "native-member <native-member@users.noreply.scopevcs.com>";
const SYSTEM: &str = "Scope <noreply@scopevcs.com>";

async fn get(native: &Native, uri: &str, bearer: Option<&str>) -> Value {
    let (status, bytes) = native.call("GET", uri, bearer, None).await;
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    body
}

async fn history(native: &Native, query: &str, bearer: Option<&str>) -> Vec<(Value, Value)> {
    let uri = format!("/v1/repos/owner/repo/history?{query}");
    let page = get(native, &uri, bearer).await;
    page["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| (entry["author"].clone(), entry["message"].clone()))
        .collect()
}

fn credited(author: Option<&str>, message: &str) -> (Value, Value) {
    (json!(author), json!(message))
}

impl GitBridge {
    async fn log(&self, dir: &str) -> Vec<String> {
        let log = self.ok(dir, None, &["log", "--format=%an <%ae>|%s"]).await;
        assert!(
            !log.contains(&test_owner_id()) && !log.contains(".invalid"),
            "{log}"
        );
        log.lines().map(str::to_string).collect()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mixed_zone_changes_stay_anonymous_in_partial_view_history_and_git() {
    let bridge = GitBridge::start(native().await).await;
    let native = &bridge.native;
    let readme = b"public readme\n";
    let ops = [upsert("/README.md", readme)];
    native
        .push("private", &owner(), &ops, vec![upload(readme)])
        .await;
    bridge.clone_ok("private", Some(&owner()), "full").await;
    let files = [
        ("secret/plan.txt", "launch key\n"),
        ("README.md", "rotated\n"),
    ];
    bridge.commit("full", &files, MIXED).await;
    bridge
        .push_ok("full", &owner(), "private", "HEAD:refs/heads/main")
        .await;
    bridge.clone_ok("public", Some(&member()), "member").await;
    bridge
        .commit("member", &[("docs/guide.md", "guide\n")], PUBLIC)
        .await;
    bridge
        .push_ok("member", &member(), "public", "HEAD:refs/heads/main")
        .await;

    let seeded = credited(Some("owner"), "native change");
    let public = history(native, "view=public", None).await;
    let shown = credited(Some("native-member"), PUBLIC);
    let projected = credited(None, PROJECTED);
    assert_eq!(public, [shown.clone(), projected, seeded.clone()]);
    let full = history(native, "view=private", Some(&owner())).await;
    let mixed = credited(Some("owner"), MIXED);
    assert_eq!(full, [shown, mixed, seeded]);
    let searched = history(native, "view=public&search=launch", None).await;
    assert!(searched.is_empty(), "{searched:?}");

    let page = get(native, "/v1/repos/owner/repo/history?view=public", None).await;
    let mixed_id = page["entries"][1]["id"].as_str().unwrap().to_string();
    for (view, bearer, author, message) in [
        ("public", None, Value::Null, PROJECTED),
        ("private", Some(owner()), json!("owner"), MIXED),
    ] {
        let uri = format!("/v1/repos/owner/repo/history/{mixed_id}?view={view}");
        let detail = get(native, &uri, bearer.as_deref()).await;
        assert_eq!(
            (&detail["author"], &detail["message"]),
            (&author, &json!(message))
        );
    }

    bridge.clone_ok("public", None, "anonymous").await;
    let expected = [
        format!("{MEMBER}|{PUBLIC}"),
        format!("{SYSTEM}|{PROJECTED}"),
        format!("{OWNER}|native change"),
    ];
    assert_eq!(bridge.log("anonymous").await, expected);
    bridge
        .ok("full", Some(&owner()), &["pull", "--quiet", "--rebase"])
        .await;
    let expected = [
        format!("{MEMBER}|{PUBLIC}"),
        format!("{OWNER}|{MIXED}"),
        format!("{OWNER}|native change"),
    ];
    assert_eq!(bridge.log("full").await, expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn git_history_never_reroots_across_export_strides() {
    let bridge = GitBridge::start(native().await).await;
    let native = &bridge.native;
    let commit = |index: usize| async move {
        let bytes = format!("revision {index}\n").into_bytes();
        let ops = [upsert("/counter.txt", &bytes)];
        native
            .push("private", &owner(), &ops, vec![upload(&bytes)])
            .await;
    };
    let head = |dir: &'static str| bridge.ok(dir, None, &["rev-parse", "HEAD"]);
    let root = |dir: &'static str| bridge.ok(dir, None, &["rev-list", "--max-parents=0", "HEAD"]);
    for index in 0..300 {
        commit(index).await;
    }
    bridge.clone_ok("private", Some(&owner()), "work").await;
    let (first_root, mut previous) = (root("work").await, head("work").await);
    for (round, count) in [(1, 100), (2, 120), (3, 60)] {
        for index in 0..count {
            commit(1000 * round + index).await;
        }
        bridge
            .ok("work", Some(&owner()), &["pull", "--quiet", "--ff-only"])
            .await;
        let back = format!("HEAD~{count}");
        assert_eq!(
            bridge.ok("work", None, &["rev-parse", &back]).await,
            previous
        );
        assert_eq!(root("work").await, first_root);
        previous = head("work").await;
    }
    let last = format!("revision {}\n", 3000 + 59);
    assert_eq!(bridge.read("work", "counter.txt"), Some(last));
    bridge.clone_ok("private", Some(&owner()), "fresh").await;
    assert_eq!(head("fresh").await, previous);
    let fsck = bridge
        .git("fresh", None, &["fsck", "--connectivity-only"])
        .await;
    assert!(fsck.status.success(), "{}", text(&fsck));
}
