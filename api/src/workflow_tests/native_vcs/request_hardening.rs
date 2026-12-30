use super::{
    requests::{README, changed_paths, request_uri},
    slabs::{frame, large},
    *,
};
use scope_postgres::db::NativeObjectLocation;
use serde_json::{Value, json};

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

    let report = native.compact_public(0).await;
    assert_eq!(report.objects, 1);
    let synced = native.sync("public", &member(), true).await;
    assert_eq!(synced.published_slabs.len(), 1);
    for slab in &synced.published_slabs {
        let frames = native.public_slab(&slab.slab_id).await;
        assert_eq!(frames, vec![frame(README)]);
    }
    let stored = native
        .state
        .metadata
        .native_vcs()
        .stored_objects(TEST_REPO_ID, &[zone("public")], &ids, false)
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

    native
        .push_files("private", &owner(), &[("/docs/released.bin", &big)])
        .await;
    let released = native.public_slab(&request_slab).await;
    assert_eq!(released, vec![frame(&big)]);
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
