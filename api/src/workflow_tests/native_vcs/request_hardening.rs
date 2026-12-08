use super::{
    requests::{KEY, README, changed_paths, request_uri},
    slabs::{frame, large},
    *,
};
use crate::{
    use_cases::request_checks::checks_view,
    vcs::compaction::compact_inline_objects,
    workflow_tests::{
        fake_github::{GITHUB_REPOSITORY_ID, check_run, deliver_event},
        git_request_refs::github_checks::{REQUIRED_CHECK, connect_github},
    },
};
use scope_postgres::db::NativeObjectLocation;
use serde_json::{Value, json};
use std::time::Duration;

#[tokio::test]
async fn native_request_drafts_never_reach_published_objects_slabs_or_possession() {
    let native = native().await;
    native.seed_main().await;
    let request_id = native.start_request_id(&owner(), "draft", "private").await;
    let draft = b"unpublished draft plaintext\n".to_vec();
    let big = large(300 * 1024, 7);
    native
        .revise_files(
            ("private", &owner()),
            &request_id,
            &[("/docs/draft.md", &draft), ("/docs/big.bin", &big)],
        )
        .await;
    let ids = vec![blob_id(&draft), blob_id(&big)];
    assert!(
        native
            .objects("public", &member(), ids.clone())
            .await
            .is_empty()
    );
    assert!(
        native
            .objects("private", &owner(), ids.clone())
            .await
            .is_empty()
    );

    let incarnation = native.incarnation().await;
    let public = zone("public");
    let report = compact_inline_objects(&native.state, TEST_REPO_ID, &incarnation, &public, 0)
        .await
        .unwrap();
    assert_eq!(report.objects, 1);
    let synced = native.sync("public", &member(), true).await;
    assert_eq!(synced.published_slabs.len(), 1);
    for slab in &synced.published_slabs {
        let frames = native
            .slab_objects("public", &member(), "public", &slab.slab_id)
            .await;
        assert_eq!(frames, vec![frame(README)]);
    }
    let stored = native
        .state
        .metadata
        .native_vcs()
        .stored_objects(TEST_REPO_ID, &[public], &ids, false)
        .await
        .unwrap();
    assert_eq!(stored.len(), 2);
    let request_slab = stored
        .iter()
        .find_map(|object| match &object.location {
            NativeObjectLocation::Slab { slab_id, .. } => Some(slab_id.clone()),
            NativeObjectLocation::Inline => None,
        })
        .unwrap();
    for bearer in [member(), owner()] {
        let status = native
            .slab("public", &bearer, "public", &request_slab)
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    let stolen = [upsert("/docs/stolen.md", &draft)];
    let ticket = native.prepare("public", &member(), &stolen).await;
    let (status, body) = native
        .apply_raw("public", &member(), ticket.ticket_id, &stolen, Vec::new())
        .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "{}",
        String::from_utf8_lossy(&body)
    );
}

#[tokio::test]
async fn native_request_merges_publish_the_slabs_of_large_request_files() {
    let native = native().await;
    native.seed_main().await;
    let request_id = native.start_request_id(&owner(), "large", "private").await;
    let big = large(300 * 1024, 3);
    native
        .revise_files(
            ("private", &owner()),
            &request_id,
            &[("/docs/big.bin", &big)],
        )
        .await;
    assert!(
        native
            .open("public", &member())
            .await
            .published_slabs
            .is_empty()
    );
    let (status, merged) = native.submit_and_merge(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");

    let opened = native.open("public", &member()).await;
    assert_eq!(opened.published_slabs.len(), 1);
    let synced = native.sync("public", &member(), true).await;
    assert_eq!(synced.published_slabs, opened.published_slabs);
    assert!(synced.published_slabs[0].max_seq > 0);
    let frames = native
        .slab_objects(
            "public",
            &member(),
            "public",
            &opened.published_slabs[0].slab_id,
        )
        .await;
    assert_eq!(frames, vec![frame(&big)]);
    assert_eq!(native.main_file("/docs/big.bin").await.unwrap(), big);
}

#[tokio::test]
async fn native_request_reviews_follow_current_policy_and_redact_hidden_revisions() {
    let native = native().await;
    native.seed_main().await;
    let request_id = native.start_request_id(&member(), "plans", "public").await;
    let author = ("public", member());
    let author = (author.0, author.1.as_str());
    let first = native
        .revise_files(author, &request_id, &[("/plans/secret.md", b"v1\n")])
        .await;
    let second = native
        .revise_files(author, &request_id, &[("/plans/secret.md", b"v2\n")])
        .await;
    native.submit(&member(), &request_id).await;
    let request = native
        .json_ok("GET", &request_uri(&request_id, ""), &member(), None)
        .await;
    let review_base = &request["request"]["change"]["base"]["review_base_oid"];
    let visible = native.changes(&member(), &request_id, "").await;
    assert_eq!(changed_paths(&visible), ["plans/secret.md"]);
    assert_eq!(&visible["comparison"]["base_oid"], review_base, "{visible}");
    assert_ne!(visible["comparison"]["base_oid"], json!(first.head_oid));

    native
        .set_rules(&[("/secret/**", "private"), ("/plans/**", "private")])
        .await;
    let hidden = native.changes(&member(), &request_id, "").await;
    assert!(changed_paths(&hidden).is_empty(), "{hidden}");
    assert_eq!(hidden["comparison"]["base_oid"], Value::Null, "{hidden}");
    assert_eq!(hidden["comparison"]["head_oid"], Value::Null, "{hidden}");
    assert_eq!(hidden["revisions"][0]["commits"], json!([]), "{hidden}");
    let (status, _) = native
        .file_diff(
            &member(),
            &request_id,
            &second.revision_id,
            "plans/secret.md",
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let changes_uri = request_uri(&request_id, "/changes");
    let wrong = "a".repeat(40);
    for commit in [second.head_oid.as_str(), wrong.as_str()] {
        let uri = format!(
            "{changes_uri}?revision={}&commit={commit}",
            second.revision_id
        );
        let (status, body) = native.json("GET", &uri, &member(), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    }
    let uri = format!("{changes_uri}?commit={}", second.head_oid);
    let (status, body) = native.json("GET", &uri, &member(), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let full = native.changes(&owner(), &request_id, "").await;
    assert_eq!(changed_paths(&full), ["plans/secret.md"]);
    assert_eq!(full["comparison"]["head_oid"], json!(second.head_oid));
}

#[tokio::test]
async fn native_history_pruning_reclaims_objects_of_closed_and_merged_requests() {
    let native = native().await;
    let first = b"first\n".to_vec();
    native
        .push(
            "public",
            &member(),
            &[upsert("/a.txt", &first)],
            vec![upload(&first)],
        )
        .await;
    let owner_bearer = owner();
    let author = ("private", owner_bearer.as_str());
    let stored = |blobs: Vec<Vec<u8>>| {
        let ids = blobs.iter().map(|bytes| blob_id(bytes)).collect::<Vec<_>>();
        let store = native.state.metadata.native_vcs();
        async move {
            store
                .stored_objects(TEST_REPO_ID, &[zone("public")], &ids, false)
                .await
                .unwrap()
                .len()
        }
    };
    let mut released = Vec::new();
    for (name, submitted) in [("deleted-draft", false), ("closed", true)] {
        let blob = format!("{name} plaintext\n").into_bytes();
        let request_id = native.start_request_id(&owner(), name, "private").await;
        native
            .revise_files(author, &request_id, &[("/docs/closed.md", &blob)])
            .await;
        if submitted {
            native.submit(&owner(), &request_id).await;
        }
        native
            .json_ok("DELETE", &request_uri(&request_id, ""), &owner(), None)
            .await;
        assert_eq!(stored(vec![blob.clone()]).await, usize::from(submitted));
        released.push(blob);
    }
    let merged_blob = b"merged then replaced\n".to_vec();
    let merged_id = native.start_request_id(&owner(), "merged", "private").await;
    native
        .revise_files(author, &merged_id, &[("/c.txt", &merged_blob)])
        .await;
    let (status, merged) = native.submit_and_merge(&merged_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    for (path, bytes) in [("/c.txt", &b"replaced\n"[..]), ("/a.txt", b"second\n")] {
        native
            .push(
                "public",
                &member(),
                &[upsert(path, bytes)],
                vec![upload(bytes)],
            )
            .await;
    }

    assert_eq!(native.prune_public().await.objects, 2);
    released.push(merged_blob);
    assert_eq!(stored(released).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_requests_with_a_github_connection_wait_for_github_checks_before_merging() {
    let mut native = native().await;
    let github = connect_github(&mut native.state, &[REQUIRED_CHECK]).await;
    native.app = router(native.state.clone());
    native.seed_main().await;
    let request_id = native
        .start_request_id(&owner(), "connected", "private")
        .await;
    let revised = native
        .revise_files(
            ("private", &owner()),
            &request_id,
            &[("/docs/ci.md", b"ci\n")],
        )
        .await;
    native.submit(&owner(), &request_id).await;
    native.state.check_refreshes.settled().await;
    let recovering = native
        .state
        .metadata
        .requests()
        .requests_needing_check_recovery(None, 100)
        .await
        .unwrap();
    assert!(recovering.iter().all(|request| request.id != request_id));
    let repo = native
        .state
        .metadata
        .repositories()
        .repository_record(TEST_REPO_ID)
        .await
        .unwrap()
        .unwrap();
    let request = native
        .state
        .metadata
        .requests()
        .request_by_id(&request_id)
        .await
        .unwrap()
        .unwrap();
    let view = checks_view(&native.state, &repo, &request).await.unwrap();
    let evaluation = view.evaluation.unwrap();
    assert!(evaluation.asks_github(), "{evaluation:?}");
    assert_ne!(evaluation.tested_oid, revised.head_oid);
    let pending = tokio::time::timeout(Duration::from_secs(60), native.merge_request(&request_id))
        .await
        .unwrap();
    assert_ne!(pending.0, StatusCode::OK, "{}", pending.1);
    let tested = evaluation.tested_oid.clone();
    let run = check_run(1, REQUIRED_CHECK, &tested, Some("success"));
    github.report_check_runs(&tested, vec![run]);
    let subject = json!({ "id": 1, "head_sha": tested });
    deliver_event(
        &native.state,
        "check_run",
        "completed",
        GITHUB_REPOSITORY_ID,
        subject,
    )
    .await;
    let merged = tokio::time::timeout(Duration::from_secs(60), native.merge_request(&request_id))
        .await
        .unwrap();
    assert_eq!(merged.0, StatusCode::OK, "{}", merged.1);
    assert_eq!(native.main_file("/docs/ci.md").await.unwrap(), b"ci\n");
    assert_eq!(native.main_file("/secret/key.txt").await.unwrap(), KEY);
}

#[tokio::test]
async fn native_three_deep_stacks_review_and_merge_only_their_own_changes() {
    let native = native().await;
    native.seed_main().await;
    let owner_bearer = owner();
    let author = ("private", owner_bearer.as_str());
    let a = native
        .start_request_id(&owner(), "stack-a", "private")
        .await;
    let a_rev = native
        .revise_files(author, &a, &[("/docs/a.md", b"a1\n")])
        .await;
    native.submit(&owner(), &a).await;
    let b = native.start_stacked(&a, &a_rev, "stack-b").await;
    let b_rev = native
        .revise_files(
            author,
            &b,
            &[("/docs/a.md", b"a2\n"), ("/docs/b.md", b"b1\n")],
        )
        .await;
    native.submit(&owner(), &b).await;
    let c = native.start_stacked(&b, &b_rev, "stack-c").await;
    let c_rev = native
        .revise_files(author, &c, &[("/docs/b.md", b"b2\n")])
        .await;
    native.submit(&owner(), &c).await;

    let diff = |request: String, revision: String, path: &'static str| {
        let native = &native;
        async move {
            let (status, diff) = native.file_diff(&owner(), &request, &revision, path).await;
            assert_eq!(status, StatusCode::OK, "{diff}");
            (
                diff["old_content"]["text"].clone(),
                diff["new_content"]["text"].clone(),
            )
        }
    };
    let bearer = owner();
    assert_eq!(
        changed_paths(&native.changes(&bearer, &c, "").await),
        ["docs/b.md"]
    );
    assert_eq!(
        diff(c.clone(), c_rev.revision_id.clone(), "docs/b.md").await,
        (json!("b1\n"), json!("b2\n"))
    );
    assert_eq!(
        changed_paths(&native.changes(&bearer, &b, "").await),
        ["docs/a.md", "docs/b.md"]
    );

    for (merging, next, next_rev, own) in [
        (&a, &b, &b_rev, vec!["docs/a.md", "docs/b.md"]),
        (&b, &c, &c_rev, vec!["docs/b.md"]),
    ] {
        let (status, merged) = native.merge_request(merging).await;
        assert_eq!(status, StatusCode::OK, "{merged}");
        let retargeted = native
            .json_ok("GET", &request_uri(next, ""), &owner(), None)
            .await;
        assert_eq!(retargeted["request"]["change"]["base"]["kind"], "main");
        assert_eq!(changed_paths(&native.changes(&bearer, next, "").await), own);
        let edited = diff(next.clone(), next_rev.revision_id.clone(), own[0]).await;
        assert_ne!(edited.0, Value::Null, "{edited:?}");
    }
    let (status, merged) = native.merge_request(&c).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(native.main_file("/docs/a.md").await.unwrap(), b"a2\n");
    assert_eq!(native.main_file("/docs/b.md").await.unwrap(), b"b2\n");
}

#[tokio::test]
async fn native_requests_merge_into_an_empty_main() {
    let native = native().await;
    assert!(
        native
            .open("private", &owner())
            .await
            .inline_manifests
            .is_empty()
    );
    let request_id = native
        .start_request_id(&owner(), "first-change", "private")
        .await;
    native
        .revise_files(
            ("private", &owner()),
            &request_id,
            &[("/README.md", b"first\n")],
        )
        .await;
    let (status, merged) = native.submit_and_merge(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(merged["request"]["state"], "Merged", "{merged}");
    assert_eq!(native.main_file("/README.md").await.unwrap(), b"first\n");
}
