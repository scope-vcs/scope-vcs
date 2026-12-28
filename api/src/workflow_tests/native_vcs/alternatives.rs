use super::requests::{repo_uri, request_uri};
use super::*;
use serde_json::json;
use sha2::{Digest, Sha256};

#[tokio::test]
async fn combining_alternatives_pins_sources_and_merges_only_the_chosen_request() {
    let native = native().await;
    native.seed_main().await;
    let actor = owner();
    let revise = async |id: &str, contents: &[u8]| {
        native
            .revise_files(("public", &actor), id, &[("/lookup", contents)])
            .await
    };
    let detail = async |id: &str| native.app.get(request_uri(id, ""), &actor).ok().await;
    let index = native.start_request_id(&actor, "index", "public").await;
    let original = revise(&index, b"index").await;
    native.submit(&actor, &index).await;
    let alternative = |name: &str| json!({"name": name, "view": "public", "alternative_to": index});
    let mut different_view = alternative("cache");
    different_view["view"] = json!("private");
    native
        .app
        .post(repo_uri("requests"), &actor, different_view)
        .expect_status(StatusCode::CONFLICT)
        .await;
    let cache = native.start_with(&actor, alternative("cache")).await;
    let cached = revise(&cache, b"cache").await;
    native.submit(&actor, &cache).await;

    native.close(&cache).await;
    assert_eq!(native.reopen(&cache).await.0, StatusCode::OK);
    let mut combined = alternative("combined");
    let description = "Keep the index — cache the result.";
    combined["description_markdown"] = json!(description);
    combined["derived_from"] = json!([
        {"request_id": index, "revision_id": original.revision_id},
        {"request_id": cache, "revision_id": cached.revision_id},
    ]);
    let updated = revise(&index, b"faster index").await;
    native
        .app
        .post(repo_uri("requests"), &actor, &combined)
        .expect_status(StatusCode::CONFLICT)
        .await;
    combined["derived_from"][0]["revision_id"] = json!(updated.revision_id);
    let chosen = native.start_with(&actor, combined).await;
    assert_eq!(
        detail(&chosen).await["request"]["description_markdown"],
        description
    );
    let activity = native
        .app
        .get(request_uri(&chosen, "/activity?after=0&limit=1"), &actor)
        .ok()
        .await;
    let identity = &activity["events"][0]["payload"]["Started"]["identity"];
    assert_eq!(identity["description_byte_count"], description.len());
    assert_eq!(
        identity["description_sha256"],
        hex::encode(Sha256::digest(description))
    );
    let head = revise(&chosen, b"cached index").await.head_oid;
    native.submit(&actor, &chosen).await;
    let new_cache = revise(&cache, b"new cache").await;
    let sources = &detail(&chosen).await["links"]["derived_from"];
    for (id, revision) in [
        (&index, &updated.revision_id),
        (&cache, &cached.revision_id),
    ] {
        assert!(
            sources
                .as_array()
                .unwrap()
                .iter()
                .any(|source| source["request"]["id"] == *id && source["revision_id"] == *revision)
        );
    }
    let draft = native
        .start_with(&actor, alternative("private-draft"))
        .await;
    revise(&draft, b"experiment").await;
    let queue = native
        .app
        .get(repo_uri("requests/queue?section=active&limit=1"), None)
        .ok()
        .await;
    let row = &queue["requests"][0];
    assert_eq!(row["open_approaches"], 3);
    for id in [&index, &cache, &chosen] {
        assert!(row["approach_ids"].as_array().unwrap().contains(&json!(id)));
    }
    assert!(queue["next_cursor"].is_null());
    assert!(!queue.to_string().contains(&draft));

    let visible = native.app.get(request_uri(&chosen, ""), None).ok().await;
    assert_eq!(
        visible["links"]["alternatives"].as_array().unwrap().len(),
        2
    );
    assert!(!visible.to_string().contains(&draft));
    native
        .app
        .post(
            repo_uri("requests"),
            &member(),
            json!({"name": "hidden", "view": "public", "alternative_to": draft}),
        )
        .expect_status(StatusCode::NOT_FOUND)
        .await;
    let related = native.start_request_id(&actor, "related", "public").await;
    revise(&related, b"other").await;
    native.submit(&actor, &related).await;
    native
        .app
        .post(
            request_uri(&chosen, "/links"),
            &actor,
            json!({"resolve": [related], "stop_resolving": []}),
        )
        .ok()
        .await;

    let merge = |confirmed: &[&str]| {
        native.app.post(
            request_uri(&chosen, "/merge"),
            &actor,
            json!({"expected_head_oid": head, "expected_alternative_revision_ids": confirmed}),
        )
    };
    assert_eq!(native.merge_request(&chosen).await.0, StatusCode::CONFLICT);
    merge(&[&updated.revision_id])
        .expect_status(StatusCode::CONFLICT)
        .await;
    merge(&[&updated.revision_id, &cached.revision_id])
        .expect_status(StatusCode::CONFLICT)
        .await;
    for id in [&index, &cache] {
        assert_eq!(detail(id).await["request"]["state"], "Open");
    }
    merge(&[&new_cache.revision_id, &updated.revision_id])
        .ok()
        .await;
    assert_eq!(native.main_file("/lookup").await.unwrap(), b"cached index");
    for id in [&index, &cache] {
        assert_eq!(detail(id).await["request"]["state"], "Closed");
    }
    assert_eq!(native.reopen(&index).await.0, StatusCode::CONFLICT);
    assert_eq!(detail(&related).await["request"]["state"], "Open");
    native
        .app
        .post(request_uri(&draft, "/submit"), &actor, json!({}))
        .expect_status(StatusCode::CONFLICT)
        .await;
    let queue = native
        .app
        .get(repo_uri("requests/queue?section=active"), &actor)
        .ok()
        .await;
    let saved_draft = queue["requests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["request"]["id"] == draft)
        .unwrap();
    assert_eq!(saved_draft["next_step"], "wait");
    assert_eq!(saved_draft["attention"]["group"], "waiting");
    let saved = detail(&draft).await;
    assert_eq!(saved["request"]["state"], "Draft");
    assert_eq!(saved["request"]["permissions"]["can_submit"], false);
    assert_eq!(
        detail(&cache).await["request"]["permissions"]["can_reopen"],
        false
    );
}
