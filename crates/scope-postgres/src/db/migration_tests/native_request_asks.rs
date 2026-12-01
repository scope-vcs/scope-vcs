use super::*;
use crate::db::entities;
use scope_domain::requests::{RequestAskOrigin, RequestState};
use sea_orm::EntityTrait;

#[tokio::test]
async fn ask_numbers_backfill_and_unworked_asks_drop_their_placeholder_change() {
    let (_target, db, _lease) = isolated_database().await;
    let previous_count = migrations::Migrator::migrations()
        .iter()
        .position(|migration| migration.name() == "m0124_native_request_asks")
        .unwrap();
    migrations::Migrator::up(db.as_ref(), Some(previous_count as u32))
        .await
        .unwrap();
    db.execute_unprepared(
        r#"
        INSERT INTO scope_users (id, handle, email, email_verified)
            VALUES ('ask-owner', 'ask-owner', 'ask-owner@example.test', TRUE);
        INSERT INTO scope_repositories (
            id, owner_handle, name, owner_user_id, publication_state, change_version,
            content_version, repo_config, policy, incarnation_id
        ) VALUES ('ask-owner/repo', 'ask-owner', 'repo', 'ask-owner', 'Ready',
            1, 1, '{}', '{}', 'repoi_native_asks');
        INSERT INTO scope_github_accounts (github_user_id, login, account_type, updated_at_unix)
            VALUES (7, 'tomasz-k', 'User', 1);
        INSERT INTO scope_requests (
            id, repo_id, name, author_user_id, author_role, audience, base_kind,
            review_base_oid, base_version, main_ancestor_oid, head_oid, stack_status,
            stack_depth, title, description_markdown, activity_version, created_at_unix,
            updated_at_unix, asker_github_user_id, github_issue_number, ask_source_url,
            ask_text_markdown, asked_at_unix, closed_at_unix, closed_by_user_id, close_reason
        ) VALUES
            ('req_unworked', 'ask-owner/repo', 'gh-142', NULL, 'Public', 'public', 'Main',
                repeat('a',40), 1, repeat('a',40), repeat('a',40), 'main', 1,
                'Login times out', '', 1, 10, 10, 7, 142,
                'https://github.com/o/r/issues/142', 'Slow sign-in', 5, NULL, NULL, NULL),
            ('req_worked', 'ask-owner/repo', 'login-fix', 'ask-owner', 'Owner', 'public', 'Main',
                repeat('a',40), 1, repeat('a',40), repeat('a',40), 'main', 1,
                'Export drops headers', '', 2, 10, 11, 7, 97,
                'https://github.com/o/r/issues/97', '', 3, NULL, NULL, NULL),
            ('req_closed', 'ask-owner/repo', 'gh-98', NULL, 'Public', 'public', 'Main',
                repeat('a',40), 1, repeat('a',40), repeat('a',40), 'main', 1,
                'Dark mode', '', 2, 10, 12, 7, 98,
                'https://github.com/o/r/issues/98', '', 5, 12, 'ask-owner', 'not_planned'),
            ('req_plain', 'ask-owner/repo', 'plain-change', 'ask-owner', 'Owner', 'private', 'Main',
                repeat('a',40), 1, repeat('a',40), repeat('b',40), 'main', 1,
                'Plain', '', 1, 10, 10, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL),
            ('req_legacy_r1', 'ask-owner/repo', 'r-1', 'ask-owner', 'Owner', 'private', 'Main',
                repeat('a',40), 1, repeat('a',40), repeat('c',40), 'main', 1,
                'Legacy', '', 1, 10, 10, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL);
        "#,
    )
    .await
    .unwrap();

    migrations::Migrator::up(db.as_ref(), None).await.unwrap();

    let load = |id: &'static str| {
        let db = db.clone();
        async move {
            entities::request::Entity::find_by_id(id)
                .one(db.as_ref())
                .await
                .unwrap()
                .unwrap()
                .try_into_domain()
                .unwrap()
        }
    };
    let worked = load("req_worked").await;
    let unworked = load("req_unworked").await;
    let closed = load("req_closed").await;
    let plain = load("req_plain").await;
    let legacy = load("req_legacy_r1").await;
    assert_eq!(
        [&worked, &closed, &unworked].map(|request| request.ask.as_ref().unwrap().number),
        [2, 3, 4]
    );
    assert_eq!(legacy.handle(), "r-1");
    assert_eq!(unworked.change, None);
    assert_eq!(unworked.state(), RequestState::Asked);
    assert_eq!(unworked.handle(), "r-4");
    assert_eq!(
        unworked.ask.unwrap().origin,
        RequestAskOrigin::GitHubIssue {
            github_account_id: 7,
            github_issue_number: 142,
            source_url: "https://github.com/o/r/issues/142".to_string(),
        }
    );
    assert_eq!(closed.change, None);
    assert_eq!(closed.state(), RequestState::Closed);
    assert_eq!(worked.branch_name(), Some("login-fix"));
    assert_eq!(worked.state(), RequestState::Asked);
    assert_eq!(plain.ask, None);
    assert_eq!(plain.state(), RequestState::Draft);

    for broken in [
        "UPDATE scope_requests SET head_oid = NULL WHERE id = 'req_plain'",
        "UPDATE scope_requests SET name = 'revived' WHERE id = 'req_unworked'",
        "UPDATE scope_requests SET ask_number = 2 WHERE id = 'req_unworked'",
        "UPDATE scope_requests SET closed_at_unix = 12, closed_by_user_id = 'ask-owner'
            WHERE id = 'req_unworked'",
        "UPDATE scope_requests SET asker_user_id = 'ask-owner' WHERE id = 'req_worked'",
    ] {
        assert!(db.execute_unprepared(broken).await.is_err(), "{broken}");
    }
    migrations::assert_exact_state(db.as_ref()).await.unwrap();
}
