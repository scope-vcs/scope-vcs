use super::*;
use crate::git::upload::pkt_line;
use std::io::Write as _;

const SHALLOW: [&str; 4] = ["fetch", "--quiet", "--depth=1", "origin"];

fn text_file(seed: u64) -> String {
    let next = |state: &u64| {
        let state = state.wrapping_mul(6_364_136_223_846_793_005);
        Some(state.wrapping_add(1_442_695_040_888_963_407))
    };
    std::iter::successors(Some(seed), next)
        .skip(1)
        .take(400)
        .map(|line| format!("{line:016x}\n"))
        .collect()
}

impl ViewRepo {
    async fn open(
        &self,
        bearer: &str,
        (name, view): (&str, &str),
        files: &[(&str, &str)],
    ) -> String {
        let id = self.native.start_request_id(bearer, name, view).await;
        let files = files
            .iter()
            .map(|(path, contents)| (*path, contents.as_bytes()))
            .collect::<Vec<_>>();
        self.native.revise_files((view, bearer), &id, &files).await;
        id
    }

    async fn branch(&self, dir: &str, name: &str, base: &str) {
        let args = ["checkout", "--quiet", "-B", name, base];
        self.ok(dir, None, &args).await;
    }

    async fn assert_fresh_clone(&self, bearer: &str, name: &str, files: &[(&str, &str)]) {
        let fresh = ViewRepo::serve(Native::of(self.state().clone())).await;
        fresh.clone_ok("private", Some(bearer), "fresh").await;
        let fetch = format!("refs/requests/{name}:refs/remotes/scope/{name}");
        let url = fresh.url("private");
        fresh
            .ok("fresh", Some(bearer), &["fetch", "--quiet", &url, &fetch])
            .await;
        let fsck = ["fsck", "--full", "--strict", "--no-dangling"];
        fresh.ok("fresh", None, &fsck).await;
        for (path, contents) in files {
            let blob = format!("scope/{name}:{path}");
            let shown = fresh.ok("fresh", None, &["show", &blob]).await;
            assert_eq!(shown, contents.trim(), "{path}");
        }
    }

    async fn assert_landed(&self, bearer: &str, name: &str, large: &str) {
        let url = self.url("public");
        let refspec = format!("+refs/requests/{name}:refs/remotes/landed/{name}");
        self.ok("work", Some(bearer), &["fetch", "--quiet", &url, &refspec])
            .await;
        let blob = format!("landed/{name}:large");
        let shown = self.ok("work", None, &["show", &blob]).await;
        assert_eq!(shown, large.trim());
    }

    pub(super) fn pack(&self, dir: &str, new: &str, relied_on: &[&str]) -> Vec<u8> {
        let excluded = relied_on.iter().map(|oid| format!("^{oid}\n"));
        let revisions = std::iter::once(format!("{new}\n")).chain(excluded);
        let options = ["--revs", "--thin", "--shallow"];
        self.pack_objects(dir, &options, &revisions.collect::<String>())
    }

    pub(super) fn pack_objects(&self, dir: &str, options: &[&str], wanted: &str) -> Vec<u8> {
        let mut pack = std::process::Command::new("git")
            .current_dir(self.dir(dir))
            .args(["pack-objects", "--stdout", "--quiet"])
            .args(options)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = pack.stdin.take().unwrap();
        stdin.write_all(wanted.as_bytes()).unwrap();
        drop(stdin);
        pack.wait_with_output().unwrap().stdout
    }

    async fn send(
        &self,
        (bearer, view, git_ref): (&str, &str, &str),
        (dir, new, relied_on): (&str, &str, &[&str]),
        capabilities: &str,
    ) -> (StatusCode, String) {
        let packed = self.pack(dir, new, relied_on);
        let command = format!("{} {new} {git_ref}\0{capabilities}\n", "0".repeat(40));
        let mut body = pkt_line(command.as_bytes());
        body.extend_from_slice(b"0000");
        body.extend(packed);
        let request = Request::builder()
            .method("POST")
            .uri(format!("/git/{view}/{TEST_REPO_ID}/git-receive-pack"))
            .header(AUTHORIZATION, bearer)
            .header("content-type", "application/x-git-receive-pack-request")
            .body(Body::from(body))
            .unwrap();
        let response = self.app().oneshot(request).await.unwrap();
        let status = response.status();
        let answer = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        (status, String::from_utf8_lossy(&answer).into_owned())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clone_holding_other_requests_pushes_the_files_they_also_change() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    bridge.native.seed_main().await;
    let (large, asset) = (text_file(1), text_file(2));
    bridge
        .native
        .push_files("private", &owner, &[("/large", b"one line\n")])
        .await;
    let theirs = [("/large", large.as_str()), ("/asset", asset.as_str())];
    let first = bridge.open(&owner, ("first", "private"), &theirs).await;
    let longer = format!("{large}second\n");
    bridge
        .open(&owner, ("second", "private"), &[("/large", &longer)])
        .await;

    for dir in ["cut", "full"] {
        bridge.clone_ok("private", Some(&owner), dir).await;
        bridge.ok(dir, Some(&owner), &SHALLOW).await;
        if dir == "full" {
            let deep = ["fetch", "--quiet", "--depth=1000000", "origin"];
            bridge.ok(dir, Some(&owner), &deep).await;
        }
        let shallow = ["rev-parse", "--is-shallow-repository"];
        let cut = bridge.ok(dir, None, &shallow).await;
        assert_eq!(cut, (dir == "cut").to_string());
        bridge.fetch_requests(dir, Some(&owner), "private").await;
        let edited = format!("{large}{dir}\n");
        for (shape, base, files) in [
            ("delta", "origin/main", vec![("large", edited.as_str())]),
            ("same", "origin/main", vec![("asset", asset.as_str())]),
            ("above", "scope/first", vec![("large", edited.as_str())]),
        ] {
            let name = format!("{dir}-{shape}");
            bridge
                .native
                .start_request_id(&owner, &name, "private")
                .await;
            bridge.branch(dir, &name, base).await;
            bridge.commit(dir, &files, &name).await;
            let refspec = format!("HEAD:refs/requests/{name}");
            bridge.push_ok(dir, &owner, "private", &refspec).await;
            bridge.assert_fresh_clone(&owner, &name, &files).await;
        }
    }

    bridge.branch("cut", "main", "origin/main").await;
    let on_main = [("asset", asset.as_str()), ("large", longer.as_str())];
    bridge.commit("cut", &on_main, "Main").await;
    bridge
        .push_ok("cut", &owner, "private", "HEAD:refs/heads/main")
        .await;

    let kept = [("large", large.as_str()), ("asset", asset.as_str())];
    let stack = bridge.start_stacked_on(&first, "stacked").await;
    bridge.branch("full", "stacked", "scope/first").await;
    let above = format!("{longer}stacked\n");
    bridge
        .commit("full", &[("large", above.as_str())], "Stacked")
        .await;
    bridge
        .push_ok("full", &owner, "private", "HEAD:refs/requests/stacked")
        .await;
    assert_eq!(bridge.change(&stack).await["stack_depth"], 2);
    bridge.native.close(&first).await;
    bridge
        .assert_fresh_clone(&owner, "full-same", &kept[1..])
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_push_borrows_only_from_requests_its_sender_was_shown() {
    let bridge = ViewRepo::serve(native().await).await;
    let (owner, member) = (owner(), member());
    bridge.native.seed_main().await;
    let (large, asset) = (text_file(3), text_file(4));
    let files = [("/large", large.as_str()), ("/asset", asset.as_str())];
    let shown = bridge.open(&owner, ("shown", "public"), &files).await;
    bridge
        .open(&member, ("mine", "public"), &[("/mine", "mine\n")])
        .await;
    bridge.clone_ok("public", Some(&owner), "work").await;
    bridge.fetch_requests("work", Some(&owner), "public").await;
    let tip = bridge.ok("work", None, &["rev-parse", "scope/shown"]).await;
    let edited = format!("{large}edited\n");

    let attempt = async |bearer: &str, name: &str, tip: &str, files: &[(&str, &str)], report| {
        bridge.native.start_request_id(bearer, name, "public").await;
        bridge.branch("work", name, "origin/main").await;
        let new = bridge.commit("work", files, "Push").await;
        let main = bridge.ok("work", None, &["rev-parse", "origin/main"]).await;
        let git_ref = format!("refs/requests/{name}");
        let relied_on = [main.as_str(), tip];
        let to = (bearer, "public", git_ref.as_str());
        bridge.send(to, ("work", &new, &relied_on), report).await
    };
    let delta = [("large", edited.as_str())];
    let same = [("asset", asset.as_str())];

    bridge.branch("work", "unsent", "origin/main").await;
    let unknown_files = [("large", text_file(5)), ("asset", text_file(6))];
    let [(_, base), (_, other)] = &unknown_files;
    let unsent = bridge
        .commit("work", &[("large", base), ("asset", other)], "Unsent")
        .await;
    let base = format!("{base}edited\n");
    for (shape, hidden, unknown) in [
        ("delta", delta.as_slice(), [("large", base.as_str())]),
        ("same", same.as_slice(), [("asset", other.as_str())]),
    ] {
        let report = "report-status";
        let name = format!("hidden-{shape}");
        let hidden = attempt(&member, &name, &tip, hidden, report).await;
        let name = format!("unsent-{shape}");
        let unknown = attempt(&member, &name, &unsent, &unknown, report).await;
        assert!(hidden.1.contains("fetch, then push again"), "{hidden:?}");
        assert_eq!(hidden.1.replace("hidden", "unsent"), unknown.1);
        assert_eq!(hidden.0, unknown.0);
    }

    for (name, report, answer) in [
        ("reported", "report-status", "ok refs/requests/reported"),
        ("silent", "", ""),
    ] {
        let (status, sent) = attempt(&owner, name, &tip, &delta, report).await;
        assert_eq!(status, StatusCode::OK, "{sent}");
        assert!(sent.contains(answer), "{sent}");
        bridge.assert_landed(&owner, name, &edited).await;
    }

    bridge.native.submit(&owner, &shown).await;
    bridge.native.close(&shown).await;
    let base = format!("{large}moved\n");
    let late = [("large", base.as_str()), ("asset", asset.as_str())];
    let moved = attempt(&owner, "moved", &tip, &late, "report-status").await;
    assert!(moved.1.contains("fetch, then push again"), "{moved:?}");
    bridge.fetch_requests("work", Some(&owner), "public").await;
    bridge
        .push_ok("work", &owner, "public", "HEAD:refs/requests/moved")
        .await;
    bridge.assert_landed(&owner, "moved", &base).await;
}
