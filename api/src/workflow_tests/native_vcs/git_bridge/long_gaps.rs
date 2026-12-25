use super::*;

const UNREAD_CHANGES: usize = 270;
const FILES: usize = 60;

impl ViewRepo {
    async fn change_unread(&self) {
        let owner = owner();
        for round in 3..UNREAD_CHANGES {
            let contents = format!("{round}\n");
            let files = [("/counter", contents.as_bytes())];
            self.native.push_files("private", &owner, &files).await;
        }
        let push = |files| self.native.push_files("private", &owner, files);
        push(&[("/moved", b"file\n")]).await;
        let delete = DeltaOp::Delete {
            path: ScopePath::parse("/moved").unwrap(),
        };
        self.native
            .push("private", &owner, &[delete], Vec::new())
            .await;
        push(&[("/moved/inside", b"nested\n")]).await;
    }

    async fn fetched_objects(&self, dir: &str, bearer: &str) -> usize {
        let fetched = self.git(dir, Some(bearer), &["fetch", "--progress"]).await;
        let output = text(&fetched);
        assert!(fetched.status.success(), "{output}");
        assert!(!output.contains("rejected"), "{output}");
        let total = output.split("Total ").nth(1).unwrap_or("0");
        total.split(' ').next().unwrap().parse().unwrap()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clones_keep_fetching_small_updates_after_a_long_run_of_unread_changes() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let names = (0..FILES).map(|index| format!("/file-{index}"));
    let names = names.collect::<Vec<_>>();
    let files = names
        .iter()
        .map(|name| (name.as_str(), name.as_bytes()))
        .collect::<Vec<_>>();
    bridge.native.push_files("private", &owner, &files).await;
    bridge.clone_ok("private", Some(&owner), "before").await;
    let original = bridge.ok("before", None, &["rev-parse", "HEAD"]).await;
    bridge
        .native
        .push_files("private", &owner, &[("/counter", b"read once\n")])
        .await;
    let read_once = bridge.remote_main("private", &owner).await;

    bridge.change_unread().await;
    bridge.clone_ok("private", Some(&owner), "inside").await;
    let squashed = bridge.ok("inside", None, &["rev-parse", "HEAD"]).await;
    bridge
        .native
        .push_files("private", &owner, &[("/counter", b"between\n")])
        .await;
    bridge.clone_ok("private", Some(&owner), "after").await;

    for round in ["third", "fourth"] {
        bridge
            .native
            .push_files("private", &owner, &[("/counter", round.as_bytes())])
            .await;
        let main = bridge.remote_main("private", &owner).await;
        for dir in ["before", "inside", "after"] {
            let received = bridge.fetched_objects(dir, &owner).await;
            assert!((1..FILES / 2).contains(&received), "{dir}: {received}");
            let tip = bridge.ok(dir, None, &["rev-parse", "origin/main"]).await;
            assert_eq!(tip, main, "{dir}");
            bridge
                .ok(dir, None, &["merge", "--ff-only", "origin/main"])
                .await;
            bridge.ok(dir, None, &["fsck", "--full", "--strict"]).await;
        }
    }
    let history = bridge.ok("before", None, &["rev-list", "HEAD"]).await;
    let kept = history.lines().collect::<Vec<_>>();
    assert_eq!(kept.len(), 6, "{history}");
    for published in [&original, &read_once, &squashed] {
        assert!(kept.contains(&published.as_str()), "{history}");
    }
    assert_eq!(bridge.read("before", "counter").as_deref(), Some("fourth"));
    assert_eq!(
        bridge.read("before", "moved/inside").as_deref(),
        Some("nested\n")
    );

    bridge
        .commit("before", &[("counter", "pushed\n")], "Push after the gaps")
        .await;
    bridge
        .push_ok("before", &owner, "private", "HEAD:refs/heads/main")
        .await;
    bridge.pull("inside", &owner).await;
    assert_eq!(
        bridge.read("inside", "counter").as_deref(),
        Some("pushed\n")
    );
}
