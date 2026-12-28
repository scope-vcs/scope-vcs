use super::{
    requests::{README, paths, repo_uri, request_uri, revision},
    *,
};
use serde_json::Value;

pub(super) fn delete(path: &str) -> DeltaOp {
    DeltaOp::Delete {
        path: ScopePath::parse(path).unwrap(),
    }
}

impl Native {
    pub(super) async fn files(&self, bearer: &str, query: &str) -> Vec<String> {
        paths(
            &self
                .json_ok("GET", &repo_uri(&format!("files?{query}")), bearer, None)
                .await,
        )
    }

    pub(super) async fn content(&self, bearer: &str, query: &str) -> (StatusCode, Value) {
        let uri = repo_uri(&format!("files/content?{query}"));
        self.json("GET", &uri, bearer, None).await
    }

    pub(super) async fn reopen(&self, request_id: &str) -> (StatusCode, Value) {
        let uri = request_uri(request_id, "/reopen");
        self.json("POST", &uri, &owner(), None).await
    }

    pub(super) async fn close(&self, request_id: &str) {
        self.json_ok("DELETE", &request_uri(request_id, ""), &owner(), None)
            .await;
    }

    pub(super) async fn push_public(&self, path: &str, bytes: &[u8]) {
        self.push_files("public", &member(), &[(path, bytes)]).await;
    }
}

#[tokio::test]
async fn native_request_files_compose_draft_and_stacked_trees_through_the_view() {
    let native = native().await;
    native.seed_main().await;
    let owner_bearer = owner();
    let parent_id = native
        .start_request_id(&owner(), "browse-parent", "private")
        .await;
    let rotated = b"rotated key\n";
    let ops = vec![
        upsert("/docs/parent.md", b"parent\n"),
        upsert("/secret/key.txt", rotated),
        delete("/README.md"),
    ];
    let parent_revision = native
        .revise(
            "private",
            &owner_bearer,
            &parent_id,
            &revision(ops, vec![upload(b"parent\n"), upload(rotated)]),
        )
        .await;
    let draft = format!("request={parent_id}");
    assert_eq!(
        native.files(&owner(), &draft).await,
        ["/docs/parent.md", "/secret/key.txt"]
    );
    let (status, key) = native
        .content(&owner(), &format!("{draft}&path=secret/key.txt"))
        .await;
    assert_eq!(status, StatusCode::OK, "{key}");
    assert_eq!(key["content"]["text"], "rotated key\n");
    assert_eq!(key["label"], "private");
    let (status, deleted) = native
        .content(&owner(), &format!("{draft}&path=README.md"))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{deleted}");
    assert_eq!(
        native
            .files(&owner(), &format!("{draft}&view=public"))
            .await,
        ["/docs/parent.md"]
    );
    let (status, hidden) = native
        .content(
            &owner(),
            &format!("{draft}&view=public&path=secret/key.txt"),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{hidden}");
    assert!(!hidden.to_string().contains("rotated"), "{hidden}");
    let (status, outsider) = native
        .json("GET", &repo_uri(&format!("files?{draft}")), &member(), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{outsider}");
    assert_eq!(
        native.files(&owner(), "view=private").await,
        ["/README.md", "/secret/key.txt"]
    );

    native.submit(&owner(), &parent_id).await;
    let child_id = native
        .start_stacked(&parent_id, &parent_revision, "browse-child")
        .await;
    native
        .revise_files(
            ("private", &owner_bearer),
            &child_id,
            &[
                ("/docs/parent.md", b"parent\n"),
                ("/docs/child.md", b"child\n"),
            ],
        )
        .await;
    let stacked = format!("request={child_id}");
    assert_eq!(
        native.files(&owner(), &stacked).await,
        ["/docs/child.md", "/docs/parent.md", "/secret/key.txt"]
    );
    for (path, text) in [("docs/parent.md", "parent\n"), ("docs/child.md", "child\n")] {
        let (status, file) = native
            .content(&owner(), &format!("{stacked}&path={path}"))
            .await;
        assert_eq!(status, StatusCode::OK, "{file}");
        assert_eq!(file["content"]["text"], text);
    }
}

#[tokio::test]
async fn native_request_files_open_in_a_repository_of_more_than_ten_thousand_files() {
    let native = native().await;
    let text = b"same text\n";
    let ops = (0..10_001)
        .map(|index| upsert(&format!("/src/file-{index:05}.rs"), text))
        .chain([upsert("/secret/key.txt", text)])
        .collect::<Vec<_>>();
    native
        .push("private", &owner(), &ops, vec![upload(text)])
        .await;
    let id = native.start_request_id(&owner(), "large", "private").await;
    let drafted: [(&str, &[u8]); 2] = [
        ("/secret/draft.txt", b"hidden\n"),
        ("/src/draft.rs", b"draft\n"),
    ];
    native
        .revise_files(("private", &owner()), &id, &drafted)
        .await;
    for (view, added) in [
        ("private", &["/secret/draft.txt", "/src/draft.rs"][..]),
        ("public", &["/src/draft.rs"][..]),
    ] {
        let mut expected = native.files(&owner(), &format!("view={view}")).await;
        assert!(expected.len() > 10_000);
        expected.extend(added.iter().map(ToString::to_string));
        expected.sort();
        let listed = native
            .files(&owner(), &format!("request={id}&view={view}"))
            .await;
        assert!(listed == expected, "{view}: {} files", listed.len());
    }
}

#[tokio::test]
async fn native_request_of_more_than_ten_thousand_files_says_its_list_is_cut() {
    let native = native().await;
    native.seed_main().await;
    let id = native.start_request_id(&member(), "huge", "public").await;
    let text = b"same text\n";
    let ops = (0..10_000)
        .map(|index| upsert(&format!("/src/file-{index:05}.rs"), text))
        .chain([upsert("/plans/hidden-later.md", text)])
        .collect::<Vec<_>>();
    let body = revision(ops, vec![upload(text)]);
    let pushed = native.revise("public", &member(), &id, &body).await;
    native.submit(&member(), &id).await;
    native
        .set_rules(&[("/secret/**", "private"), ("/plans/**", "private")])
        .await;

    for (reader, total, inspection) in [
        (owner(), 10_001, "Incomplete"),
        (member(), 10_000, "Complete"),
    ] {
        for mode in ["request", "push"] {
            let query = format!("?files=selected&comparison={mode}");
            let changes = native.changes(&reader, &id, &query).await;
            assert_eq!(changes["comparison"]["inspection"], inspection, "{mode}");
            assert_eq!(
                changes["comparison"]["files"].as_array().unwrap().len(),
                10_000
            );
            let commit = &changes["revisions"][0]["commits"][0];
            assert_eq!(commit["change_count"], total, "{mode}");
        }
        let last_page = format!(
            "/changes/{}/file-diffs?after=src/file-09998.rs",
            pushed.revision_id
        );
        let page = native
            .json_ok("GET", &request_uri(&id, &last_page), &reader, None)
            .await;
        assert_eq!(paths(&page["files"]), ["src/file-09999.rs"]);
    }
}

#[tokio::test]
async fn native_closed_requests_reopen_with_pinned_objects_or_refuse_when_purged() {
    let native = native().await;
    native.seed_main().await;
    let owner_bearer = owner();
    let author = ("private", owner_bearer.as_str());
    let kept = native.start_request_id(&owner(), "kept", "private").await;
    native
        .revise_files(author, &kept, &[("/docs/kept.md", README)])
        .await;
    let purged = native.start_request_id(&owner(), "purged", "private").await;
    native
        .revise_files(author, &purged, &[("/docs/purged.md", b"purged\n")])
        .await;
    for request_id in [&kept, &purged] {
        native.submit(&owner(), request_id).await;
        native.close(request_id).await;
    }
    native.push_public("/a.txt", b"one\n").await;
    native.push_public("/a.txt", b"two\n").await;
    native.prune_public().await;

    let (status, refused) = native.reopen(&purged).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert!(
        refused.to_string().contains("can no longer be read"),
        "{refused}"
    );
    let (status, reopened) = native.reopen(&kept).await;
    assert_eq!(status, StatusCode::OK, "{reopened}");
    assert_eq!(reopened["request"]["state"], "Open", "{reopened}");

    native.push_public("/README.md", b"replaced\n").await;
    native.push_public("/README.md", b"replaced again\n").await;
    native.prune_public().await;
    let pinned = native
        .state
        .metadata
        .native_vcs()
        .stored_objects(TEST_REPO_ID, &[zone("public")], &[blob_id(README)], false)
        .await
        .unwrap();
    assert_eq!(
        pinned.len(),
        1,
        "the reopened request keeps its objects pinned"
    );
}

#[tokio::test]
async fn native_deleted_drafts_leave_shared_content_to_finished_requests() {
    let native = native().await;
    native.seed_main().await;
    let owner_bearer = owner();
    let author = ("private", owner_bearer.as_str());
    let shared: &[(&str, &[u8])] = &[("/docs/shared.md", b"shared\n")];
    let mut finished = Vec::new();
    for name in ["closed", "merged"] {
        let id = native.start_request_id(&owner(), name, "private").await;
        let first = native.revise_files(author, &id, shared).await;
        native
            .revise_files(author, &id, &[("/docs/shared.md", name.as_bytes())])
            .await;
        finished.push((id, first.revision_id));
    }
    let [(closed, _), (merged, _)] = finished.as_slice() else {
        unreachable!()
    };
    let (status, body) = native.submit_and_merge(merged).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    native.submit(&owner(), closed).await;
    for round in ["first", "second"] {
        native.close(closed).await;
        let draft = native.start_request_id(&owner(), round, "private").await;
        native.revise_files(author, &draft, shared).await;
        native.close(&draft).await;
        let (status, reopened) = native.reopen(closed).await;
        assert_eq!(status, StatusCode::OK, "{reopened}");
        for (id, step) in &finished {
            let (status, diff) = native.file_diff(&owner(), id, step, "docs/shared.md").await;
            assert_eq!(status, StatusCode::OK, "{round} {diff}");
            assert_eq!(diff["new_content"]["text"], "shared\n", "{round} {diff}");
        }
    }
}

#[tokio::test]
async fn native_history_survives_both_maintenance_paths_by_default() {
    use crate::vcs::compaction::{archive_zone_history, sweep_history};

    let native = native().await;
    native.push_public("/a.txt", b"original").await;
    native.push_public("/a.txt", b"current").await;
    let eligible = crate::config::NativeHistoryWindow {
        keep_seqs: 1,
        keep_seconds: -3600,
        ..Default::default()
    };
    let public = zone("public");
    assert_eq!(sweep_history(&native.state, eligible).await.unwrap(), 0);
    assert!(
        !archive_zone_history(&native.state, TEST_REPO_ID, &public, eligible)
            .await
            .unwrap()
    );
    let sync = native.sync("public", &member(), true).await;
    assert_eq!(sync.deltas[&public].len(), 2);
    assert!(
        sync.objects
            .iter()
            .any(|object| object.bytes == b"original")
    );
    assert_eq!(native.prune_public().await.floor_seq, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn requests_merged_at_the_same_time_all_land() {
    let native = native().await;
    native.seed_main().await;
    let mut requests = Vec::new();
    for index in 0..8 {
        let id = native
            .start_request_id(&owner(), &format!("merge-{index}"), "private")
            .await;
        let path = format!("/merged-{index}");
        native
            .revise_files(("private", &owner()), &id, &[(&path, path.as_bytes())])
            .await;
        native.submit(&owner(), &id).await;
        requests.push((id, path));
    }
    let merges = requests.iter().map(|(id, _)| native.merge_request(id));
    for (status, body) in futures_util::future::join_all(merges).await {
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    for (_, path) in &requests {
        assert_eq!(
            native.main_file(path).await.as_deref(),
            Some(path.as_bytes())
        );
    }
}
