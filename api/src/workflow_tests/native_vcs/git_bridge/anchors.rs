use super::*;
use scope_postgres::db::{
    NativeAnchorQuery, NativeAnchorScope, NativeAnchorTarget, NativeGitAnchor,
};
use sha1::{Digest, Sha1};

impl GitBridge {
    async fn bump(&self, index: usize) {
        let bytes = format!("revision {index}\n").into_bytes();
        let ops = [upsert("/counter.txt", &bytes)];
        self.native
            .push("private", &owner(), &ops, vec![upload(&bytes)])
            .await;
    }

    async fn pull(&self, dir: &str) {
        self.ok(dir, Some(&owner()), &["pull", "--quiet", "--ff-only"])
            .await;
    }

    async fn head(&self, dir: &str) -> String {
        self.ok(dir, None, &["rev-parse", "HEAD"]).await
    }
}

fn target(incarnation_id: &str) -> NativeAnchorTarget<'_> {
    NativeAnchorTarget {
        repo_id: TEST_REPO_ID,
        incarnation_id,
        scope: NativeAnchorScope::View("private"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clones_far_behind_the_anchor_window_still_fast_forward() {
    let bridge = GitBridge::start(native().await).await;
    for index in 0..3 {
        bridge.bump(index).await;
    }
    bridge.clone_ok("private", Some(&owner()), "stale").await;
    let shallow = ["rev-parse", "--is-shallow-repository"];
    assert_eq!(bridge.ok("stale", None, &shallow).await, "false");
    bridge.clone_ok("private", Some(&owner()), "busy").await;
    let stale_head = bridge.head("stale").await;
    for index in 3..303 {
        bridge.bump(index).await;
        if index % 25 == 0 {
            bridge.pull("busy").await;
        }
    }
    bridge.pull("busy").await;
    let incarnation = bridge.native.incarnation().await;
    let target = target(&incarnation);
    let store = bridge.native.state.metadata.native_vcs();
    let latest = store.git_anchors(target, NativeAnchorQuery::default());
    let window = NativeAnchorQuery {
        window: 128,
        cap: 128,
        ..NativeAnchorQuery::default()
    };
    let recent = store.git_anchors(target, window).await.unwrap().chain;
    assert!(recent.iter().all(|anchor| anchor.git_oid != stale_head));
    assert_eq!(
        latest.await.unwrap().chain[0].git_oid,
        bridge.head("busy").await
    );

    bridge.pull("stale").await;
    assert_eq!(bridge.head("stale").await, bridge.head("busy").await);
    let back = bridge.ok("stale", None, &["rev-parse", "HEAD~300"]).await;
    assert_eq!(back, stale_head);
    let last = "revision 302\n".to_string();
    assert_eq!(bridge.read("stale", "counter.txt"), Some(last));
}

fn retree(anchor: &NativeGitAnchor) -> NativeGitAnchor {
    let empty = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
    let mut lines = anchor.commit_object.splitn(2, '\n');
    let (_, rest) = (lines.next(), lines.next().unwrap());
    let object = format!("tree {empty}\n{rest}");
    let mut hasher = Sha1::new();
    hasher.update(format!("commit {}\0", object.len()));
    hasher.update(&object);
    NativeGitAnchor {
        git_oid: hex::encode(hasher.finalize()),
        commit_object: object,
        ..anchor.clone()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stale_main_anchors_are_replaced_instead_of_reexported_forever() {
    let bridge = GitBridge::start(native().await).await;
    for index in 0..3 {
        bridge.bump(index).await;
    }
    bridge.clone_ok("private", Some(&owner()), "work").await;
    let incarnation = bridge.native.incarnation().await;
    let target = target(&incarnation);
    let store = bridge.native.state.metadata.native_vcs();
    let latest = store
        .git_anchors(target, NativeAnchorQuery::default())
        .await
        .unwrap()
        .chain
        .remove(0);
    let stale = retree(&latest);
    store
        .record_git_anchors(target, std::slice::from_ref(&stale), true)
        .await
        .unwrap();

    bridge.bump(3).await;
    bridge.pull("work").await;
    let query = NativeAnchorQuery {
        window: 64,
        cap: 64,
        ..NativeAnchorQuery::default()
    };
    let replaced = store.git_anchors(target, query).await.unwrap().chain;
    assert!(
        replaced
            .iter()
            .all(|anchor| anchor.git_oid != stale.git_oid)
    );
    assert_eq!(replaced[0].git_oid, bridge.head("work").await);
    bridge.bump(4).await;
    bridge.pull("work").await;
    let after = store.git_anchors(target, query).await.unwrap().chain;
    assert_eq!(after[0].git_oid, bridge.head("work").await);
    assert_eq!(after.len(), replaced.len() + 1);
}
