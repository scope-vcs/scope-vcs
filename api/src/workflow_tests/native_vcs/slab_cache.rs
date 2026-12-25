use super::{archive::window, stale_reads::PausedReads, *};
use crate::vcs::compaction::sweep_history;
use tokio::sync::Semaphore;

#[tokio::test]
async fn one_download_serves_every_reader_who_may_see_the_slab() {
    let mut native = native().await;
    let paused = Arc::new(PausedReads {
        stored: native.state.object_backend.clone(),
        reached: Semaphore::new(0),
        released: Semaphore::new(0),
    });
    native.state.object_backend = paused.clone();
    let native = Native::of(native.state);
    let (first, second) = ("first secret\n".repeat(12_000), "second\n".repeat(24_000));
    let files: &[(&str, &[u8])] = &[
        ("/secret/a.txt", first.as_bytes()),
        ("/secret/b.txt", second.as_bytes()),
    ];
    native.push_files("private", &owner(), files).await;
    assert_eq!(native.blobs().object_count(), 1);

    let owner = owner();
    let release = async {
        paused.reached.acquire().await.unwrap().forget();
        paused.released.add_permits(1);
    };
    let (one, two, same, ()) = tokio::join!(
        native.content(&owner, "path=secret/a.txt"),
        native.content(&owner, "path=secret/b.txt"),
        native.content(&owner, "path=secret/a.txt"),
        release,
    );
    assert_eq!(one.1["content"]["text"], first);
    assert_eq!(two.1["content"]["text"], second);
    assert_eq!(one, same);
    let (status, body) = native.content(&member(), "path=secret/a.txt").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(native.content(&owner, "path=secret/b.txt").await, two);
    assert_eq!(paused.reached.available_permits(), 0, "extra bucket reads");

    native
        .app
        .delete("/v1/repos/owner/repo", &owner)
        .expect_status(StatusCode::OK)
        .await;
    let (status, _) = native.content(&owner, "path=secret/a.txt").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn archiving_history_checks_the_bucket_and_not_a_remembered_slab() {
    let mut native = native().await;
    native.state.native_rollout =
        Arc::new(crate::native_rollout::NativeRollout::parse(Some(TEST_REPO_ID), None).unwrap());
    let big = slabs::large(300 * 1024, 41);
    native.push_public("/big.bin", &big).await;
    native.push_public("/next.txt", b"next").await;
    let bearer = member();
    let read = || native.objects("public", &bearer, vec![blob_id(&big)]);
    let before = read().await;
    let slab = native
        .open("public", &member())
        .await
        .published_slabs
        .remove(0);
    let incarnation = native.incarnation().await;
    let key =
        scope_vcs::slab_storage_key(TEST_REPO_ID, &incarnation, &zone("public"), &slab.slab_id);
    native.state.object_backend.delete(&key).await.unwrap();
    assert_eq!(read().await, before);
    assert!(sweep_history(&native.state, window(false)).await.is_err());
}
