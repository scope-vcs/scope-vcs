use super::*;
use crate::vcs::{BlobPacks, SlabReads};

async fn serve(state: &AppState, change: impl FnOnce(&mut AppState)) -> ViewRepo {
    let mut state = state.clone();
    change(&mut state);
    ViewRepo::serve(Native::of(state)).await
}

fn without_storage(state: &mut AppState) {
    state.object_backend = Arc::new(scope_storage::MemoryBackend::default());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn warm_fetches_skip_storage_without_sharing_drafts_or_reclassified_files() {
    let bridge = ViewRepo::serve(native().await).await;
    let (owner, member) = (owner(), member());
    bridge.native.seed_main().await;
    let asset = slabs::large(300 * 1024, 5);
    bridge
        .native
        .push_files("private", &owner, &[("/asset", &asset)])
        .await;
    let request = bridge
        .native
        .start_request_id(&owner, "draft", "private")
        .await;
    let draft = slabs::large(300 * 1024, 9);
    bridge
        .native
        .revise_files(("private", &owner), &request, &[("/draft", &draft)])
        .await;

    let state = bridge.state().clone();
    let cold = serve(&state, |state| {
        without_storage(state);
        state.blob_packs = Arc::new(BlobPacks::new(u64::MAX));
    })
    .await;
    let failed = cold.clone("private", Some(&owner), "failed").await;
    assert!(!failed.status.success(), "{}", text(&failed));
    let packs = cold.state().blob_packs.clone();
    let recovered = serve(&state, |state| state.blob_packs = packs).await;
    recovered
        .clone_ok("private", Some(&owner), "recovered")
        .await;

    let unshared = serve(&state, |state| {
        state.blob_packs = Arc::new(BlobPacks::new(0));
    })
    .await;
    unshared.clone_ok("private", Some(&owner), "unshared").await;
    let slabs_only = serve(&state, |state| {
        without_storage(state);
        state.blob_packs = Arc::new(BlobPacks::new(0));
    })
    .await;
    slabs_only
        .clone_ok("private", Some(&owner), "slabs-only")
        .await;
    let packs = unshared.state().blob_packs.clone();
    let uncached = serve(&state, |state| {
        without_storage(state);
        state.slab_reads = Arc::new(SlabReads::new(false));
        state.blob_packs = packs;
    })
    .await;
    let failed = uncached.clone("private", Some(&owner), "failed").await;
    assert!(!failed.status.success(), "{}", text(&failed));

    bridge.clone_ok("private", Some(&owner), "first").await;
    bridge
        .fetch_requests("first", Some(&owner), "private")
        .await;
    bridge
        .clone_ok("public", Some(&member), "first-member")
        .await;
    let head = bridge.ok("first", None, &["rev-parse", "HEAD"]).await;
    let secret = bridge
        .ok("first", None, &["rev-parse", "HEAD:secret/key.txt"])
        .await;
    let drafted = bridge
        .ok("first", None, &["rev-parse", "scope/draft:draft"])
        .await;

    let warm = serve(&state, without_storage).await;
    warm.clone_ok("private", Some(&owner), "again").await;
    warm.fetch_requests("again", Some(&owner), "private").await;
    assert_eq!(warm.ok("again", None, &["rev-parse", "HEAD"]).await, head);
    assert!(warm.has_object("again", &drafted).await);
    warm.ok("again", None, &["fsck", "--full", "--strict"])
        .await;
    warm.clone_ok("public", Some(&member), "outside").await;
    let url = warm.url("public");
    for hidden in [&secret, &drafted] {
        assert!(!warm.has_object("outside", hidden).await);
        let wanted = warm
            .git("outside", Some(&member), &["fetch", &url, hidden])
            .await;
        assert!(!wanted.status.success(), "{}", text(&wanted));
    }

    bridge
        .native
        .push_files("private", &owner, &[("/notes", b"small update\n")])
        .await;
    warm.pull("again", &owner).await;
    assert_eq!(
        warm.read("again", "notes").as_deref(),
        Some("small update\n")
    );

    bridge
        .native
        .set_rules(&[("/secret/**", "private"), ("/asset", "private")])
        .await;
    let public_asset = bridge.ok("first", None, &["rev-parse", "HEAD:asset"]).await;
    bridge.clone_ok("public", Some(&member), "narrowed").await;
    assert!(!bridge.has_object("narrowed", &public_asset).await);
    let wanted = bridge
        .git(
            "narrowed",
            Some(&member),
            &["fetch", &bridge.url("public"), &public_asset],
        )
        .await;
    assert!(!wanted.status.success(), "{}", text(&wanted));
}
