use super::*;
use crate::db::NativeChangeSummary;

#[tokio::test]
async fn history_summaries_match_each_change_without_reading_its_files() {
    let store = store_with_repo().await;
    let vcs = &store.native_vcs();
    mixed_history(vcs).await;
    let private = vec![
        upsert("/secret/plan.txt", b"p2"),
        upsert("/.scope/config.json", b"c1"),
    ];
    let mut rebuild = commit(vec![zone_commit("private", 1, private)], Vec::new());
    rebuild.author_id = "scope".into();
    vcs.commit(named(rebuild, "private")).await.unwrap();

    let zones = [zone("public"), zone("private")];
    let query = |window, author, limit| NativeChangeQuery {
        repo_id: REPO,
        zones: &zones,
        window,
        search: None,
        redacted_message: None,
        author,
        limit,
    };
    let all = || {
        query(
            NativeChangeWindow::Before(None),
            NativeAuthorFilter::All,
            10,
        )
    };
    let mixed_seq = vcs.full_view_summaries(all()).await.unwrap()[2].repo_seq;
    let (before, after) = (
        NativeChangeWindow::Before,
        NativeChangeWindow::After(mixed_seq),
    );
    let mut counts = Vec::new();
    for (window, author, limit) in [
        (before(None), NativeAuthorFilter::All, 10),
        (before(None), NativeAuthorFilter::All, 1),
        (before(None), NativeAuthorFilter::Exclude("scope"), 1),
        (before(None), NativeAuthorFilter::Only("scope"), 10),
        (before(Some(mixed_seq + 1)), NativeAuthorFilter::All, 1),
        (after, NativeAuthorFilter::All, 1),
    ] {
        let summaries = vcs
            .full_view_summaries(query(window, author, limit))
            .await
            .unwrap();
        let mut restricted = vcs
            .restricted_view_summaries(query(window, author, limit))
            .await
            .unwrap();
        for summary in &mut restricted {
            let id = summary.change_id;
            let change = vcs.change(REPO, &zones, &id).await.unwrap().unwrap();
            let files = change
                .zones
                .iter()
                .flat_map(|zone| zone.ops.iter().map(|op| (zone.zone.clone(), op.path())));
            let control = files
                .clone()
                .filter(|(_, path)| path.as_str().starts_with("/.scope"))
                .map(|(zone, path)| (zone, path.clone()))
                .collect::<Vec<_>>();
            assert_eq!(std::mem::take(&mut summary.control_paths), control);
            let expected = NativeChangeSummary {
                file_count: files.count() as u64,
                control_paths: Vec::new(),
                other_zones: change.other_zones,
                change_id: change.change_id,
                repo_seq: change.repo_seq,
                author_id: change.author_id,
                message: change.message,
                occurred_at_unix: change.occurred_at_unix,
            };
            assert_eq!(*summary, expected);
        }
        assert_eq!(summaries, restricted);
        counts.push(
            summaries
                .iter()
                .map(|summary| summary.file_count)
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(
        counts,
        [vec![2, 1, 2], vec![2], vec![1], vec![2], vec![2], vec![1]]
    );

    store
        .db
        .execute_unprepared(r#"UPDATE scope_vcs_delta_log SET ops_json = '[{"op":"unknown"}]'"#)
        .await
        .unwrap();
    assert_eq!(vcs.full_view_summaries(all()).await.unwrap().len(), 3);
    assert_eq!(vcs.restricted_view_summaries(all()).await.unwrap().len(), 3);
}
