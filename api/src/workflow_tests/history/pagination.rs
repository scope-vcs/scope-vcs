use super::*;

fn public_page(cursor: Option<&str>) -> String {
    match cursor {
        Some(cursor) => format!("{HISTORY}?view=public&before={cursor}"),
        None => format!("{HISTORY}?view=public"),
    }
}

#[tokio::test]
async fn history_cursor_survives_appended_history_and_a_restart_starts_from_the_new_head() {
    let state = test_state_with_repo();
    private_except(&state, &["/README.md"]).await;
    seed_pushes(&state, 1..=55).await;
    let first = read(&state, &public_page(None), false).await;
    assert_eq!(source_ids(&first), push_ids((6..=55).rev()));
    let cursor = first["next_cursor"].as_str().unwrap();

    seed_pushes(&state, 56..=56).await;
    let continued = read(&state, &public_page(Some(cursor)), false).await;
    assert_eq!(continued["generation"], first["generation"]);
    assert_eq!(source_ids(&continued), push_ids((1..=5).rev()));
    assert!(continued["next_cursor"].is_null());

    let restarted = read(&state, &public_page(None), false).await;
    assert_eq!(restarted["generation"], first["generation"]);
    assert_ne!(restarted["head_oid"], first["head_oid"]);
    assert_eq!(restarted["entries"].as_array().unwrap().len(), 50);
    let cursor = restarted["next_cursor"].as_str().unwrap();
    let second = read(&state, &public_page(Some(cursor)), false).await;
    assert_eq!(second["generation"], restarted["generation"]);
    assert_eq!(second["entries"].as_array().unwrap().len(), 6);
    let mut paged = source_ids(&restarted);
    paged.extend(source_ids(&second));
    assert_eq!(paged, push_ids((1..=56).rev()));
    assert!(second["next_cursor"].is_null());
}

#[tokio::test]
async fn history_cursor_continues_across_reprojection_while_entry_urls_remain_stable() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    private_except(&state, &["/README.md", "/docs.md"]).await;
    let files = [("/README.md", "version 1"), ("/docs.md", "docs")];
    seed_main(&state, "push 1", &files).await;
    seed_pushes(&state, 2..=51).await;

    let first = read(&state, &public_page(None), false).await;
    assert_eq!(source_ids(&first), push_ids((2..=51).rev()));
    let original_id = first["entries"][49]["id"].as_str().unwrap().to_string();
    let cursor = first["next_cursor"].as_str().unwrap();

    reclassify(&state, &["/README.md"]).await;
    let continued = read(&state, &public_page(Some(cursor)), false).await;
    assert_eq!(continued["generation"], first["generation"]);
    assert_eq!(source_ids(&continued), push_ids(1..=1));
    assert_eq!(continued["entries"][0]["message"], PROJECTED);
    assert!(continued["entries"][0]["author"].is_null());
    assert!(continued["next_cursor"].is_null());

    let restarted = read(&state, &public_page(None), false).await;
    assert_eq!(source_ids(&restarted), source_ids(&first));
    let all = read(&state, &format!("{HISTORY}?view=public&feed=all"), false).await;
    assert_eq!(source_ids(&all), source_ids(&first));
    let full = read(&state, &format!("{HISTORY}?view=private&feed=all"), true).await;
    assert_eq!(full["entries"][0]["kind"], "visibility_change");
    assert_eq!(source_ids(&full)[1..], source_ids(&first)[..49]);
    let cursor = restarted["next_cursor"].as_str().unwrap();
    let second = read(&state, &public_page(Some(cursor)), false).await;
    assert_eq!(second["generation"], restarted["generation"]);
    assert_eq!(source_ids(&second), push_ids(1..=1));

    let rv2 = change_id("push 2");
    let detail = read(&state, &format!("{HISTORY}/{rv2}?view=public"), false).await;
    assert_eq!(detail["source_id"], rv2);
    assert_eq!(detail["id"], original_id);
    let rv1 = change_id("push 1");
    let detail = read(&state, &format!("{HISTORY}/{rv1}?view=public"), false).await;
    assert_eq!(changed_files(&detail), [("/README.md", "Added", "public")]);
    let owner = read(&state, &format!("{HISTORY}/{rv1}?view=private"), true).await;
    assert_eq!(owner["message"], "push 1");
}
