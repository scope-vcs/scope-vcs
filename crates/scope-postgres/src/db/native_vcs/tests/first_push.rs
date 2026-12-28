use super::*;

#[tokio::test]
async fn only_one_first_push_publishes_agent_files() {
    let store = store_with_repo().await;
    let vcs = store.native_vcs();
    let awaiting = "UPDATE scope_repositories SET publication_state = 'AwaitingFirstPush'";
    store.db.execute_unprepared(awaiting).await.unwrap();
    let push = |path: &str| {
        commit(
            vec![zone_commit("public", 0, vec![upsert(path, b"rules")])],
            vec![inline("public", b"rules")],
        )
    };
    let mut by_member = push("/CLAUDE.md");
    by_member.author_id = "member".into();
    let refused = vcs.commit_push(by_member, None, None).await.err().unwrap();
    assert_eq!(refused.kind, PostgresErrorKind::Conflict);

    let (left, right) = tokio::join!(
        vcs.commit_push(push("/CLAUDE.md"), None, None),
        vcs.commit_push(push("/docs/CLAUDE.md"), None, None),
    );
    let (landed, refused) = match (left, right) {
        (Ok(landed), Err(refused)) | (Err(refused), Ok(landed)) => (landed, refused),
        _ => panic!("exactly one first push must land"),
    };
    assert_eq!(landed.response.merged_paths, 1);
    assert_eq!(refused.kind, PostgresErrorKind::Conflict);

    store.db.execute_unprepared(awaiting).await.unwrap();
    let late = vcs.commit_push(push("/apps/CLAUDE.md"), None, None).await;
    assert_eq!(late.err().unwrap().kind, PostgresErrorKind::Conflict);
}
