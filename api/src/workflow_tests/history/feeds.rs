use super::*;

const FLIPS: usize = 51;

fn flip(index: usize) -> String {
    format!("/flip/{index}.md")
}

async fn seed_flips(state: &AppState) {
    let paths = (0..FLIPS).map(flip).collect::<Vec<_>>();
    let contents = (0..FLIPS)
        .map(|index| format!("flip {index}"))
        .collect::<Vec<_>>();
    let files = paths
        .iter()
        .zip(&contents)
        .map(|(path, content)| (path.as_str(), content.as_str()))
        .collect::<Vec<_>>();
    seed_main(state, "flips", &files).await;
    for published in 0..FLIPS {
        let mut public = vec!["/README.md".to_string()];
        public.extend((0..=published).map(flip));
        let public = public.iter().map(String::as_str).collect::<Vec<_>>();
        reclassify(state, &public).await;
    }
}

#[tokio::test]
async fn history_feed_filters_before_pagination_and_details_remain_addressable() {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    let unknown = format!("{HISTORY}?feed=unknown");
    assert_eq!(
        status(&state, &unknown, true).await,
        StatusCode::BAD_REQUEST
    );
    private_except(&state, &["/README.md"]).await;
    seed_pushes(&state, 1..=55).await;
    seed_flips(&state).await;

    for view in ["public", "private"] {
        let first = read(&state, &format!("{HISTORY}?view={view}"), true).await;
        assert_eq!(first["feed"], "updates");
        assert_eq!(source_ids(&first), push_ids((6..=55).rev()));
        let cursor = first["next_cursor"].as_str().unwrap();
        let mismatch = format!("{HISTORY}?view={view}&feed=all&before={cursor}");
        assert_eq!(
            status(&state, &mismatch, true).await,
            StatusCode::BAD_REQUEST
        );
        let rest = read(
            &state,
            &format!("{HISTORY}?view={view}&before={cursor}"),
            true,
        )
        .await;
        assert_eq!(source_ids(&rest), push_ids((1..=5).rev()));

        let all = read(&state, &format!("{HISTORY}?view={view}&feed=all"), true).await;
        assert_eq!(all["feed"], "all");
        let entries = all["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 50);
        assert!(
            entries
                .iter()
                .all(|entry| entry["kind"] == "visibility_change"
                    && entry["message"] == REBUILD_MESSAGE
                    && entry["author"].is_null())
        );
        assert_eq!(
            entries[0]["occurred_at_unix"].is_number(),
            view == "private"
        );
        let visibility = format!("{HISTORY}?view={view}&feed=visibility");
        let visibility = read(&state, &visibility, true).await;
        assert_eq!(visibility["feed"], "visibility");
        assert_eq!(visibility["entries"], all["entries"]);
        assert_ne!(visibility["next_cursor"], all["next_cursor"]);
        let cursor = visibility["next_cursor"].as_str().unwrap();
        let older = format!("{HISTORY}?view={view}&feed=visibility&before={cursor}");
        let older = read(&state, &older, true).await;
        assert_eq!(older["entries"].as_array().unwrap().len(), 1);
        assert!(older["next_cursor"].is_null());

        let id = entries[0]["source_id"].as_str().unwrap();
        let detail = read(&state, &format!("{HISTORY}/{id}?view={view}"), true).await;
        assert_eq!(detail["older_source_id"], entries[1]["source_id"]);
        assert!(detail["newer_source_id"].is_null());
        assert_eq!(detail["kind"], "visibility_change");
        assert_eq!(detail["file_change_count"], 1);
        assert_eq!(changed_files(&detail), [("/flip/50.md", "Added", "public")]);
        assert!(detail["visibility_changes"].as_array().unwrap().is_empty());
        let base = format!("{HISTORY}/{id}/file-diff?view={view}&path=/flip/50.md");
        let diff = read(&state, &base, true).await;
        assert_eq!(diff["kind"], "Added");
        assert!(diff["old_content"].is_null());
        assert_text_content(&diff["new_content"], "flip 50");
        for missing in [
            format!("{base}&visibility_change=missing"),
            format!("{HISTORY}/{id}/file-diff?view={view}&path=/flip/49.md"),
            format!("{HISTORY}/{id}/file-diff?view={view}&path=/README.md"),
        ] {
            assert_eq!(
                status(&state, &missing, true).await,
                StatusCode::NOT_FOUND,
                "{missing}"
            );
        }
    }
}
