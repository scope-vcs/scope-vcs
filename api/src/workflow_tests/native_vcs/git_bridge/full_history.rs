use super::*;

const COMMITS: usize = 300;
const PARTIAL: &str = "this history is partial";
const JOIN: &str = "--update-shallow";

impl ViewRepo {
    async fn count(&self, dir: &str) -> usize {
        let count = ["rev-list", "--count", "origin/main"];
        self.ok(dir, None, &count).await.parse().unwrap()
    }

    async fn is_shallow(&self, dir: &str) -> bool {
        let shallow = ["rev-parse", "--is-shallow-repository"];
        self.ok(dir, None, &shallow).await == "true"
    }

    async fn grow(&self, commits: std::ops::Range<usize>) {
        for commit in commits {
            let line = format!("line {commit}\n");
            let hidden = format!("hidden {commit}\n");
            let files = [
                ("/log.txt", line.as_bytes()),
                ("/secret/key.txt", hidden.as_bytes()),
            ];
            let shown = if commit % 10 == 0 { 2 } else { 1 };
            self.native
                .push_files("private", &owner(), &files[..shown])
                .await;
            if commit % 100 == 0 {
                self.remote_main("private", &owner()).await;
                self.remote_main("public", &owner()).await;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clones_and_deep_fetches_bring_every_commit_the_view_may_see() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    bridge.grow(0..COMMITS).await;
    for view in ["private", "public"] {
        let main = bridge.remote_main(view, &owner).await;
        for (name, deepen) in [
            ("unshallowed", "--unshallow"),
            ("deepened", "--depth=1000000"),
        ] {
            let (url, dir) = (bridge.url(view), format!("{view}-{name}"));
            let clone = ["clone", "--quiet", "--depth=128", &url, &dir];
            bridge.ok("", Some(&owner), &clone).await;
            assert_eq!(bridge.count(&dir).await, 128);
            let fetched = bridge.git(&dir, Some(&owner), &["fetch", deepen]).await;
            assert!(fetched.status.success(), "{}", text(&fetched));
        }
        let (url, old) = (bridge.url(view), format!("{view}-v0"));
        let v0 = ["-c", "protocol.version=0"];
        let clone = [&v0[..], &["clone", "--quiet", &url, &old]].concat();
        let cloned = bridge.git("", Some(&owner), &clone).await;
        assert!(text(&cloned).contains("--unshallow"), "{}", text(&cloned));
        let unshallow = [&v0[..], &["fetch", "--quiet", "--unshallow"]].concat();
        bridge.ok(&old, Some(&owner), &unshallow).await;
        let fresh = format!("{view}-fresh");
        let cloned = bridge.clone(view, Some(&owner), &fresh).await;
        assert!(!text(&cloned).contains(PARTIAL), "{}", text(&cloned));
        for name in ["unshallowed", "deepened", "v0", "fresh"] {
            let dir = format!("{view}-{name}");
            assert_eq!(bridge.count(&dir).await, COMMITS, "{dir}");
            assert!(!bridge.is_shallow(&dir).await, "{dir}");
            bridge.ok(&dir, None, &["fsck", "--strict"]).await;
            let tip = bridge.ok(&dir, None, &["rev-parse", "origin/main"]).await;
            assert_eq!(tip, main);
            let old = ["show", "origin/main~290:log.txt"];
            assert_eq!(bridge.ok(&dir, None, &old).await, "line 9");
            let every = ["cat-file", "--batch-all-objects", "--batch"];
            let objects = bridge.ok(&dir, None, &every).await;
            let leaks = objects.contains("secret") || objects.contains("hidden");
            assert_eq!(leaks, view == "private", "{dir}");
        }
    }
    for view in ["private", "public"] {
        let dir = format!("{view}-unshallowed");
        let file = format!("{view}.txt");
        bridge.pull(&dir, &owner).await;
        bridge.commit(&dir, &[(&file, "pushed\n")], "Pushed").await;
        bridge
            .push_ok(&dir, &owner, view, "HEAD:refs/heads/main")
            .await;
    }
    let fetched = bridge.git("public-fresh", Some(&owner), &["fetch"]).await;
    assert!(fetched.status.success(), "{}", text(&fetched));
    assert_eq!(bridge.count("public-fresh").await, COMMITS + 2);

    let main = bridge.remote_main("private", &owner).await;
    let damage = "UPDATE scope_vcs_delta_log SET ops_json = '[]' WHERE zone_seq = 5";
    bridge.native.sql(damage).await;
    let cloned = bridge.clone("private", Some(&owner), "damaged").await;
    assert!(text(&cloned).contains(PARTIAL), "{}", text(&cloned));
    assert_eq!(bridge.count("damaged").await, (COMMITS + 2) / 2);
    assert_eq!(bridge.remote_main("private", &owner).await, main);

    set_test_file_zones(&bridge.native.state, &[("/log.txt", "private")]).await;
    let deep = ["fetch", "--depth=1000000", "origin"];
    let fetched = bridge.git("private-fresh", Some(&owner), &deep).await;
    assert!(fetched.status.success(), "{}", text(&fetched));
    assert!(text(&fetched).contains(PARTIAL), "{}", text(&fetched));
    for view in ["private", "public"] {
        let dir = format!("{view}-after");
        let cloned = bridge.clone(view, Some(&owner), &dir).await;
        assert!(cloned.status.success(), "{}", text(&cloned));
        assert!(text(&cloned).contains(PARTIAL), "{}", text(&cloned));
        assert!(bridge.count(&dir).await <= 2);
        let every = ["cat-file", "--batch-all-objects", "--batch"];
        let objects = bridge.ok(&dir, None, &every).await;
        assert!(!objects.contains("line 1\n"), "{objects}");
        assert_eq!(objects.contains("log.txt"), view == "private", "{objects}");
        let (url, dir) = (bridge.url(view), format!("{view}-empty"));
        let init = ["init", "--quiet", "-b", "main", &dir];
        bridge.ok("", None, &init).await;
        let pull = ["pull", &url, "main"];
        let refused = text(&bridge.git(&dir, Some(&owner), &pull).await);
        assert!(refused.contains(JOIN), "{refused}");
        let joined = ["pull", "--quiet", JOIN, &url, "main"];
        bridge.ok(&dir, Some(&owner), &joined).await;
        let head = bridge.ok(&dir, None, &["rev-parse", "HEAD"]).await;
        assert_eq!(head, bridge.remote_main(view, &owner).await);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fetch_names_the_command_for_a_request_git_leaves_out_of_a_clone() {
    const LEAVES_OUT: &str = "without failing";
    let bridge = ViewRepo::serve(native().await).await;
    let (owner, native) = (owner(), &bridge.native);
    bridge.grow(0..5).await;
    let old = native.start_request_id(&owner, "old", "private").await;
    let draft = [("/old.txt", b"old\n".as_slice())];
    native.revise_files(("private", &owner), &old, &draft).await;
    bridge.grow(5..150).await;
    let new = native.start_request_id(&owner, "new", "private").await;
    let draft = [("/new.txt", b"new\n".as_slice())];
    native.revise_files(("private", &owner), &new, &draft).await;
    let url = bridge.url("private");
    let clone = ["clone", "--quiet", "--depth=1", &url, "short"];
    bridge.ok("", Some(&owner), &clone).await;
    bridge.clone_ok("private", Some(&owner), "full").await;
    let fetch = async |dir: &str, options: &[&str]| {
        let args = [&["fetch"], options].concat();
        let fetched = bridge.git(dir, Some(&owner), &args).await;
        assert!(fetched.status.success(), "{}", text(&fetched));
        text(&fetched)
    };
    let has = async |dir: &str, name: &str| {
        let verify = ["rev-parse", "--quiet", "--verify", name];
        bridge.git(dir, None, &verify).await.status.success()
    };
    let (old, new) = ("refs/requests/old:refs/old", "refs/requests/new:refs/new");

    let said = fetch("full", &["origin", old, new]).await;
    assert!(!said.contains(LEAVES_OUT), "{said}");
    let said = fetch("short", &["origin", new]).await;
    assert!(!said.contains(LEAVES_OUT), "{said}");
    assert!(has("short", "refs/new").await);
    let said = fetch("short", &["origin", old]).await;
    assert!(said.contains("--update-shallow"), "{said}");
    assert!(!has("short", "refs/old").await);
    fetch("short", &["--update-shallow", "origin", old]).await;
    let file = bridge.ok("short", None, &["show", "refs/old:old.txt"]);
    assert_eq!(file.await, "old");
    bridge.grow(150..151).await;
    let said = fetch("short", &["origin", "main:refs/remotes/origin/main", old]).await;
    assert!(!said.contains(LEAVES_OUT), "{said}");
    let main = bridge.remote_main("private", &owner).await;
    let tip = ["rev-parse", "origin/main"];
    assert_eq!(bridge.ok("short", None, &tip).await, main);
}
