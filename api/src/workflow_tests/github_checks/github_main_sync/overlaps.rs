use super::*;
use crate::after_commit::Wakeup;
use futures_util::FutureExt;
use std::io::Write;

struct HeldSync {
    head: PathBuf,
    pipe: fs::File,
    syncing: tokio::task::JoinHandle<usize>,
}

impl HeldSync {
    async fn answer(mut self, head: Option<&str>) -> usize {
        let kept = fs::read(self.head.with_extension("kept")).unwrap();
        fs::rename(self.head.with_extension("kept"), &self.head).unwrap();
        let answer = head.map_or(kept.as_slice(), str::as_bytes);
        self.pipe.write_all(answer).unwrap();
        drop(self.pipe);
        self.syncing.await.unwrap()
    }
}

impl Synced {
    async fn sync_held_at_github(&self) -> HeldSync {
        self.sql("UPDATE scope_github_main_syncs SET next_attempt_at_unix = 0")
            .await;
        let started_at = unix_now() - 1;
        let head = self.fake.repository_path().join("HEAD");
        fs::rename(&head, head.with_extension("kept")).unwrap();
        rustix::fs::mkfifoat(rustix::fs::CWD, &head, rustix::fs::Mode::RWXU).unwrap();
        let syncing = tokio::spawn({
            let state = self.state.clone();
            async move {
                let synced = github::main_sync::sync_due_github_main(&state, started_at).await;
                synced.unwrap()
            }
        });
        let pipe = tokio::task::spawn_blocking({
            let head = head.clone();
            move || fs::OpenOptions::new().write(true).open(head).unwrap()
        });
        HeldSync {
            head,
            pipe: pipe.await.unwrap(),
            syncing,
        }
    }

    fn take_wake(&self) -> bool {
        let wake = self.state.wakeups.get(Wakeup::GitHubMainSyncs);
        wake.notified().now_or_never().is_some()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sync_scope_overtakes_starts_over_with_the_current_visibility() {
    let synced = Synced::imported().await;
    synced.commit("From GitHub", &[("b.txt", "b\n")]);
    synced.push();
    synced.notify().await;
    let held = synced.sync_held_at_github().await;
    set_test_file_zones(
        &synced.state,
        &[("/secret/**", "private"), ("/b.txt", "private")],
    )
    .await;
    synced.scope_push("/scope.txt", "scope\n").await;
    assert_eq!(held.answer(None).await, 1);

    let status = synced.status().await;
    assert_eq!(status["state"], "succeeded", "{status}");
    let private = repo_uri("files?view=private");
    let private = synced.native.json_ok("GET", &private, &owner(), None).await;
    assert!(paths(&private).contains(&"/b.txt".to_string()), "{private}");
    assert_eq!(synced.history(&owner(), "private").await.len(), 3);
    let public = repo_uri("files?view=public");
    let public = synced.native.json_ok("GET", &public, &member(), None).await;
    assert_eq!(paths(&public), ["/a.txt", "/dropped.txt", "/scope.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scope_push_does_not_make_a_sync_ask_a_failing_github_again() {
    let synced = Synced::imported().await;
    synced.commit("From GitHub", &[("b.txt", "b\n")]);
    synced.push();
    synced.notify().await;
    let held = synced.sync_held_at_github().await;
    synced.scope_push("/scope.txt", "scope\n").await;
    assert_eq!(held.answer(Some("broken\n")).await, 1);

    let status = synced.status().await;
    assert_eq!(status["state"], "queued", "{status}");
    assert_eq!(synced.scope_file("/b.txt").await, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_commit_arriving_during_a_sync_is_brought_in_without_waiting_for_the_next_look() {
    let synced = Synced::imported().await;
    synced.commit("First", &[("b.txt", "b\n")]);
    synced.push();
    synced.notify().await;
    synced.take_wake();
    let held = synced.sync_held_at_github().await;
    synced.notify().await;
    assert!(synced.take_wake());
    assert_eq!(synced.sync().await, Value::Null);
    assert_eq!(held.answer(None).await, 1);

    assert!(synced.take_wake());
    synced.sync_at(unix_now() + 1).await;
    assert_eq!(synced.status().await["state"], "succeeded");
    assert!(synced.take_wake());
    synced.sync_at(unix_now() + 1).await;
    assert!(!synced.take_wake());
}
