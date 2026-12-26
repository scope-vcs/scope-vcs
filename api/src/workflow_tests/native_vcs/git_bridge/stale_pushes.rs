use super::*;
use crate::git::upload::pkt_line;
use axum::body::Bytes;
use futures_util::{StreamExt as _, stream};
use tokio::sync::oneshot;

const GIT_REF: &str = "refs/requests/overtaken";
const FORCED: &str = "+HEAD:refs/requests/overtaken";

impl ViewRepo {
    async fn push_overtaken_after_export(&self, old: &str, new: &str) -> String {
        let main = self.ok("slower", None, &["rev-parse", "origin/main"]).await;
        let pack = self.pack("slower", new, &[&main]);
        let command = format!("{old} {new} {GIT_REF}\0report-status\n");
        let mut commands = pkt_line(command.as_bytes());
        commands.extend_from_slice(b"0000");
        let (exported, overtake) = oneshot::channel();
        let (landed, resume) = oneshot::channel();
        let commands = stream::once(async move { Bytes::from(commands) });
        let pack = stream::once(async move {
            exported.send(()).unwrap();
            resume.await.unwrap();
            Bytes::from(pack)
        });
        let body = commands.chain(pack).map(Ok::<_, std::io::Error>);
        let request = Request::builder()
            .method("POST")
            .uri(format!("/git/private/{TEST_REPO_ID}/git-receive-pack"))
            .header(AUTHORIZATION, owner())
            .header("content-type", "application/x-git-receive-pack-request")
            .body(Body::from_stream(body))
            .unwrap();
        let faster = async {
            overtake.await.unwrap();
            self.push_ok("faster", &owner(), "private", FORCED).await;
            landed.send(()).unwrap();
        };
        let (response, ()) = tokio::join!(self.app().oneshot(request), faster);
        let answer = to_bytes(response.unwrap().into_body(), 64 * 1024)
            .await
            .unwrap();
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
        let answer = bridge.push_overtaken_after_export(&old, &new).await;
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
