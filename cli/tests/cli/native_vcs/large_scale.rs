use super::{Harness, read};

fn clone_private_err(harness: &Harness) -> String {
    let output = harness.output(
        harness.work.path(),
        &[
            "clone",
            "owner/repo",
            "private",
            "--view",
            "private",
            "--native",
        ],
    );
    assert!(!output.status.success());
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn open_count(harness: &Harness) -> usize {
    harness
        .take_log()
        .into_iter()
        .filter(|entry| entry == "open private")
        .count()
}

#[test]
fn clone_pages_through_chunked_manifests_and_restarts_on_changes() {
    let harness = Harness::new();
    harness.repo.lock().unwrap().open_chunk_entries = Some(1);
    harness.take_log();
    let private = harness.clone_private();
    assert_eq!(open_count(&harness), 5);
    assert_eq!(read(private.join("README.md")), "hello\n");
    assert_eq!(
        read(private.join("internal/secret.ts")),
        "export const secret = 2;\n"
    );
    assert_eq!(
        harness.run(&private, &["workspace", "status"])["clean"],
        true
    );

    let retry = Harness::new();
    {
        let mut repo = retry.repo.lock().unwrap();
        repo.open_chunk_entries = Some(1);
        repo.open_conflicts = 2;
    }
    retry.take_log();
    let dir = retry.clone_private();
    assert_eq!(open_count(&retry), 9);
    assert_eq!(read(dir.join("README.md")), "hello\n");
    assert!(
        retry
            .repo
            .lock()
            .unwrap()
            .open_entries
            .iter()
            .all(|entries| *entries == Some(scope_vcs::DEFAULT_OPEN_PAGE_ENTRIES))
    );
}

#[test]
fn clone_stops_on_persistent_conflicts_first_page_errors_and_stalled_pages() {
    let persistent = Harness::new();
    {
        let mut repo = persistent.repo.lock().unwrap();
        repo.open_chunk_entries = Some(1);
        repo.open_conflicts = usize::MAX;
    }
    let stderr = clone_private_err(&persistent);
    assert!(stderr.contains("kept changing"), "{stderr}");

    let first_page = Harness::new();
    first_page.repo.lock().unwrap().open_rejected = true;
    first_page.take_log();
    let stderr = clone_private_err(&first_page);
    assert!(!stderr.contains("kept changing"), "{stderr}");
    assert_eq!(open_count(&first_page), 1);

    let stalled = Harness::new();
    {
        let mut repo = stalled.repo.lock().unwrap();
        repo.open_chunk_entries = Some(1);
        repo.open_stalls = true;
    }
    let stderr = clone_private_err(&stalled);
    assert!(stderr.contains("empty native manifest page"), "{stderr}");
}

#[test]
fn sync_behind_the_history_floor_tells_the_user_to_clone_again() {
    let harness = Harness::new();
    let private = harness.clone_private();
    {
        let mut repo = harness.repo.lock().unwrap();
        repo.commit(&[("/README.md", Some("newer\n"))], false);
        repo.commit(&[("/README.md", Some("newest\n"))], false);
        repo.history_floor = 2;
    }
    let output = harness.output(&private, &["workspace", "sync"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("was rebuilt or pruned") && stderr.contains("scope clone --native"),
        "{stderr}"
    );
    assert_eq!(read(private.join("README.md")), "hello\n");
}
