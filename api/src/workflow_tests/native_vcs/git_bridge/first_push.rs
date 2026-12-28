use super::*;
use crate::{git::upload::pkt_line, vcs::SlabReads};
use stale_reads::PausedReads;

async fn seed(bridge: &ViewRepo, dir: &str) -> String {
    bridge
        .ok("", None, &["init", "--quiet", "-b", "main", dir])
        .await;
    bridge
        .commit(dir, &[("old.txt", "deleted later\n")], "First")
        .await;
    fs::remove_file(bridge.dir(dir).join("old.txt")).unwrap();
    let head = bridge
        .commit(dir, &[("README.md", &format!("{dir}\n"))], "Second")
        .await;
    fs::write(bridge.dir(&format!("{dir}.start")), format!("{head}\n")).unwrap();
    head
}

async fn push_without_history(bridge: &ViewRepo, dir: &str) -> std::process::Output {
    let start = bridge.dir(&format!("{dir}.start"));
    let url = bridge.url("private");
    let push = ["push", "--force", &url, "HEAD:refs/heads/main"];
    let args = [&["--shallow-file", start.to_str().unwrap()], &push[..]].concat();
    bridge.git(dir, Some(&owner()), &args).await
}

async fn push_without_files(bridge: &ViewRepo, dir: &str, head: &str) -> String {
    let pack = ["pack-objects", "--all", "--stdout", "--filter=blob:none"];
    let packed = bridge.git(dir, None, &pack).await;
    assert!(packed.status.success(), "{}", text(&packed));
    let zero = "0".repeat(40);
    let command = format!("{zero} {head} refs/heads/main\0report-status\n");
    let mut body = pkt_line(format!("shallow {head}").as_bytes());
    body.extend(pkt_line(command.as_bytes()));
    body.extend_from_slice(b"0000");
    body.extend(packed.stdout);
    let request = Request::builder()
        .method("POST")
        .uri(format!("/git/private/{TEST_REPO_ID}/git-receive-pack"))
        .header(AUTHORIZATION, owner())
        .header("content-type", "application/x-git-receive-pack-request")
        .body(Body::from(body))
        .unwrap();
    let response = bridge.app().oneshot(request).await.unwrap();
    let answer = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
    String::from_utf8_lossy(&answer).into_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_push_may_leave_out_older_commits_only_while_the_repository_is_empty() {
    let bridge = ViewRepo::serve(native_with(RepoLifecycleState::AwaitingFirstPush).await).await;
    let heads = [seed(&bridge, "one").await, seed(&bridge, "two").await];
    let answer = push_without_files(&bridge, "one", &heads[0]).await;
    let refusal = "ng refs/heads/main missing necessary objects";
    assert!(answer.contains(refusal), "{answer}");

    let pushes = tokio::join!(
        push_without_history(&bridge, "one"),
        push_without_history(&bridge, "two"),
    );
    let landed = [pushes.0.status.success(), pushes.1.status.success()];
    let (won, lost) = match landed {
        [true, false] => (0, "two"),
        [false, true] => (1, "one"),
        _ => panic!("{}{}", text(&pushes.0), text(&pushes.1)),
    };
    let winner = ["one", "two"][won];
    let url = bridge.url("private");
    let main = ["ls-remote", &url, "refs/heads/main"];
    let listed = bridge.ok("", Some(&owner()), &main).await;
    assert!(listed.starts_with(&heads[won]), "{listed}");

    let refused = push_without_history(&bridge, lost).await;
    assert!(!refused.status.success(), "{}", text(&refused));
    assert!(
        text(&refused).contains("shallow update not allowed"),
        "{}",
        text(&refused)
    );
    assert_eq!(bridge.ok("", Some(&owner()), &main).await, listed);

    bridge
        .commit(winner, &[("next.txt", "next\n")], "Third")
        .await;
    bridge
        .push_ok(winner, &owner(), "private", "HEAD:refs/heads/main")
        .await;
    bridge.clone_ok("private", Some(&owner()), "fresh").await;
    bridge.ok("fresh", None, &["fsck", "--strict"]).await;
    let tree = ["rev-parse", "HEAD^{tree}"];
    assert_eq!(
        bridge.ok("fresh", None, &tree).await,
        bridge.ok(winner, None, &tree).await
    );
    let fetch = ["fetch", "--quiet", &url, "main"];
    bridge.ok(winner, Some(&owner()), &fetch).await;
    let log = ["log", "--format=%s", "FETCH_HEAD"];
    let log = bridge.ok(winner, None, &log).await;
    assert_eq!(log, "Third\nSecond\nFirst");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_first_push_prepares_the_next_command_without_waiting_for_it() {
    let mut state = native_with(RepoLifecycleState::AwaitingFirstPush)
        .await
        .state;
    let paused = Arc::new(PausedReads {
        stored: state.object_backend.clone(),
        reached: tokio::sync::Semaphore::new(0),
        released: tokio::sync::Semaphore::new(0),
    });
    state.object_backend = paused.clone();
    state.slab_reads = Arc::new(SlabReads::with_memory(false, 0));
    let bridge = ViewRepo::serve(Native::of(state)).await;
    let owner = owner();
    seed(&bridge, "seed").await;
    let large = "stored outside the database\n".repeat(20_000);
    bridge.commit("seed", &[("large", &large)], "Large").await;
    let to_main = "HEAD:refs/heads/main";
    bridge.push_ok("seed", &owner, "private", to_main).await;

    paused.reached.acquire().await.unwrap().forget();
    bridge
        .commit("seed", &[("next.txt", "next\n")], "Next")
        .await;
    let next = bridge.push_ok("seed", &owner, "private", to_main);
    tokio::join!(next, async { paused.released.add_permits(1) });
    bridge.clone_ok("private", Some(&owner), "fresh").await;
    assert_eq!(paused.reached.available_permits(), 0);
    assert_eq!(bridge.read("fresh", "large"), Some(large));
    assert_eq!(bridge.read("fresh", "next.txt").as_deref(), Some("next\n"));
}
