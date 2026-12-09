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
        github_checks::{REQUIRED_CHECK, connect_github},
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
