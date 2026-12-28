use super::*;
use crate::git::upload::pkt_line;
use axum::body::Bytes;
use futures_util::{StreamExt as _, stream};
use scope_domain::git_commit::pruned_revision_commit;
use tokio::sync::oneshot;

const GIT_REF: &str = "refs/requests/overtaken";
const FORCED: &str = "+HEAD:refs/requests/overtaken";

fn replacing(old: &str, new: &str) -> Vec<u8> {
    let command = format!("{old} {new} {GIT_REF}\0report-status\n");
    let mut commands = pkt_line(command.as_bytes());
    commands.extend_from_slice(b"0000");
    commands
}

impl ViewRepo {
    async fn push_listing(&self, bearer: &str, view: &str) -> String {
        let listing = "info/refs?service=git-receive-pack";
        let request = Request::builder()
            .uri(format!("/git/{view}/{TEST_REPO_ID}/{listing}"))
            .header(AUTHORIZATION, bearer)
            .body(Body::empty())
            .unwrap();
        let response = self.app().oneshot(request).await.unwrap();
        let body = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        String::from_utf8_lossy(&body).into_owned()
    }

    async fn placeholder(&self, request_id: &str) -> String {
        let latest = self.state().metadata.native_vcs();
        let latest = latest.latest_request_revision(request_id).await;
        let commit = pruned_revision_commit(&latest.unwrap().unwrap().head_oid);
        fs::write(self.dir("placeholder"), commit).unwrap();
        let hash = ["hash-object", "-t", "commit", "placeholder"];
        self.ok("", None, &hash).await
    }

    async fn rebase(&self, dir: &str) -> String {
        let fetch = ["fetch", "--quiet", "--depth=1000000", "origin"];
        self.ok(dir, Some(&owner()), &fetch).await;
        let rebase = ["rebase", "--quiet", "--onto", "origin/main", "HEAD~1"];
        self.ok(dir, None, &rebase).await;
        self.ok(dir, None, &["rev-parse", "HEAD"]).await
    }

    async fn hide(&self, folder: &str) {
        let readme = format!("before hiding {folder}\n");
        let main = [("/README.md", readme.as_bytes())];
        self.native.push_files("private", &owner(), &main).await;
        let hidden = [("/secret/**", "private"), (folder, "private")];
        self.native.set_rules(&hidden).await;
    }

    async fn push_overtaken_after_export(&self, rival: &Self, old: &str, new: &str) -> String {
        let main = self.ok("slower", None, &["rev-parse", "origin/main"]).await;
        let pack = self.pack("slower", new, &[&main]);
        let commands = replacing(old, new);
        let (exported, overtake) = oneshot::channel();
        let (landed, resume) = oneshot::channel();
        let commands = stream::once(async move { Bytes::from(commands) });
        let pack = stream::once(async move {
            exported.send(()).unwrap();
            resume.await.unwrap();
            Bytes::from(pack)
        });
        let body = commands.chain(pack).map(Ok::<_, std::io::Error>);
        let faster = async {
            overtake.await.unwrap();
            rival.push_ok("faster", &owner(), "private", FORCED).await;
            landed.send(()).unwrap();
        };
        let (answer, ()) = tokio::join!(self.receive(Body::from_stream(body)), faster);
        answer
    }

    async fn receive(&self, body: Body) -> String {
        let request = Request::builder()
            .method("POST")
            .uri(format!("/git/private/{TEST_REPO_ID}/git-receive-pack"))
            .header(AUTHORIZATION, owner())
            .header("content-type", "application/x-git-receive-pack-request")
            .body(body)
            .unwrap();
        let response = self.app().oneshot(request).await.unwrap();
        let answer = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        String::from_utf8_lossy(&answer).into_owned()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn git_pushes_overtaken_after_their_export_never_replace_the_faster_revision() {
    let bridge = ViewRepo::serve(native().await).await;
    bridge.native.seed_main().await;
    let request_id = bridge
        .native
        .start_request_id(&owner(), "overtaken", "private")
        .await;
    for dir in ["slower", "faster"] {
        bridge.clone_ok("private", Some(&owner()), dir).await;
    }

    let mut old = "0".repeat(40);
    for contents in ["first\n", "second\n"] {
        let slower = [("slower.txt", contents)];
        let new = bridge.commit("slower", &slower, "Slower").await;
        let faster = [("faster.txt", contents)];
        bridge.commit("faster", &faster, "Faster").await;
        let answer = bridge
            .push_overtaken_after_export(&bridge, &old, &new)
            .await;
        let refused = format!("ng {GIT_REF} the request has a newer revision");
        assert!(answer.contains(&refused), "{answer}");
        assert_eq!(bridge.changed(&request_id).await, ["faster.txt"]);
        bridge
            .fetch_requests("slower", Some(&owner()), "private")
            .await;
        let shown = ["show", "scope/overtaken:faster.txt"];
        assert_eq!(bridge.ok("slower", None, &shown).await, contents.trim_end());
        let tip = ["rev-parse", "scope/overtaken"];
        old = bridge.ok("slower", None, &tip).await;
    }

    bridge.push_ok("slower", &owner(), "private", FORCED).await;
    assert_eq!(bridge.changed(&request_id).await, ["slower.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn creating_a_missing_git_ref_cannot_replace_a_pruned_request() {
    let bridge = ViewRepo::serve(native().await).await;
    let native = &bridge.native;
    native.seed_main().await;
    let member = member();
    let id = native.start_request_id(&member, "old", "public").await;
    let first = native
        .revise_files(("public", &member), &id, &[("/old", b"one\n")])
        .await;
    for round in ["first", "second", "third"] {
        native
            .push_files("public", &member, &[("/README.md", round.as_bytes())])
            .await;
    }
    native.prune_public().await;
    bridge.clone_ok("public", Some(&member), "writer").await;
    let listed = bridge
        .ok("writer", Some(&member), &["ls-remote", "origin"])
        .await;
    assert!(!listed.contains("refs/requests/old"), "{listed}");
    bridge
        .commit("writer", &[("other", "new\n")], "Other")
        .await;
    let refused = bridge
        .push("writer", &member, "public", "HEAD:refs/requests/old")
        .await;
    assert!(!refused.status.success(), "{}", text(&refused));
    let latest = native
        .state
        .metadata
        .native_vcs()
        .latest_request_revision(&id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(latest.revision_id, first.revision_id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_stranded_by_a_visibility_change_returns_only_over_the_revision_its_pusher_replaces()
 {
    let bridge = ViewRepo::serve(native().await).await;
    let native = &bridge.native;
    native.seed_main().await;
    let owner = owner();
    let docs: [(&str, &[u8]); 2] = [("/docs/a", b"a\n"), ("/plans/a", b"a\n")];
    native.push_files("private", &owner, &docs).await;
    let id = native
        .start_request_id(&owner, "overtaken", "private")
        .await;
    bridge.clone_ok("private", Some(&owner), "slower").await;
    bridge
        .commit("slower", &[("slower.txt", "one\n")], "Slower")
        .await;
    bridge.push_ok("slower", &owner, "private", FORCED).await;
    let child_id = bridge.start_stacked_on(&id, "child").await;
    native
        .revise_files(("private", &owner), &child_id, &[("/child", b"child\n")])
        .await;

    bridge.hide("/docs/**").await;
    let other = ViewRepo::serve(Native::of(super::request_tips::restarted(bridge.state()))).await;
    let stranded = bridge.placeholder(&id).await;
    for server in [&bridge, &other, &bridge] {
        let listed = server.push_listing(&owner, "private").await;
        assert!(
            listed.contains(&format!("{stranded} {GIT_REF}")),
            "{listed}"
        );
        let shown = server.listed(Some(&owner), "private").await;
        assert!(!shown.contains("refs/requests/"), "{shown}");
    }
    let url = bridge.url("private");
    let fetched = bridge
        .git("slower", Some(&owner), &["fetch", &url, &stranded])
        .await;
    assert!(!fetched.status.success(), "{}", text(&fetched));

    let changes = requests::request_uri(&id, "/changes");
    let (status, stranded_page) = native.json("GET", &changes, &owner, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{stranded_page}");

    let slower = bridge.rebase("slower").await;
    bridge
        .push_err(
            ("slower", &owner, "private"),
            "HEAD:refs/requests/overtaken",
            "rejected",
        )
        .await;
    assert_eq!(bridge.placeholder(&id).await, stranded);
    let child = "+HEAD:refs/requests/child";
    bridge
        .push_err(
            ("slower", &owner, "private"),
            child,
            "push the parent first",
        )
        .await;

    other.clone_ok("private", Some(&owner), "faster").await;
    other
        .commit("faster", &[("faster.txt", "one\n")], "Faster")
        .await;
    let answer = bridge
        .push_overtaken_after_export(&other, &stranded, &slower)
        .await;
    let refused = format!("ng {GIT_REF} the request has a newer revision");
    assert!(answer.contains(&refused), "{answer}");
    let landed = bridge.placeholder(&id).await;
    let listed = bridge.push_listing(&owner, "private").await;
    assert!(!listed.contains(&stranded), "{listed}");
    assert!(!listed.contains(&landed), "{listed}");

    bridge.hide("/plans/**").await;
    let listed = other.push_listing(&owner, "private").await;
    assert!(listed.contains(&format!("{landed} {GIT_REF}")), "{listed}");
    bridge.rebase("slower").await;
    let lease = format!("--force-with-lease={GIT_REF}:{stranded}");
    let late = ["push", &lease, &url, "HEAD:refs/requests/overtaken"];
    let late = bridge.git("slower", Some(&owner), &late).await;
    assert!(!late.status.success(), "{}", text(&late));
    let main = bridge
        .ok("slower", None, &["rev-parse", "origin/main"])
        .await;
    let slower = bridge.ok("slower", None, &["rev-parse", "HEAD"]).await;
    let mut late = replacing(&stranded, &slower);
    late.extend(bridge.pack("slower", &slower, &[&main]));
    let late = bridge.receive(Body::from(late)).await;
    assert!(late.contains(&format!("ng {GIT_REF}")), "{late}");
    assert_eq!(bridge.placeholder(&id).await, landed);

    bridge.push_ok("slower", &owner, "private", FORCED).await;
    assert_eq!(bridge.changed(&id).await, ["slower.txt"]);
    bridge
        .fetch_requests("slower", Some(&owner), "private")
        .await;
    let checkout = ["checkout", "--quiet", "-b", "child", "scope/overtaken"];
    bridge.ok("slower", None, &checkout).await;
    bridge
        .commit("slower", &[("child", "child\n")], "Child")
        .await;
    bridge.push_ok("slower", &owner, "private", child).await;
    assert_eq!(bridge.changed(&child_id).await, ["child"]);
    let (status, merged) = native.merge_request(&id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stranded_requests_are_offered_only_to_people_who_may_push_them() {
    let bridge = ViewRepo::serve(native().await).await;
    let native = &bridge.native;
    native.seed_main().await;
    let (owner, member) = (owner(), member());
    let mut placeholders = Vec::new();
    for (name, author) in [("owners", &owner), ("members", &member)] {
        let id = native.start_request_id(author, name, "public").await;
        native
            .revise_files(("public", author), &id, &[("/draft", b"draft\n")])
            .await;
        placeholders.push(bridge.placeholder(&id).await);
    }
    native.push_public("/docs/a", b"a\n").await;
    bridge.hide("/docs/**").await;
    let offered = bridge.push_listing(&member, "public").await;
    assert!(offered.contains(&placeholders[1]), "{offered}");
    assert!(!offered.contains("owners"), "{offered}");
    assert!(!offered.contains(&placeholders[0]), "{offered}");
}
