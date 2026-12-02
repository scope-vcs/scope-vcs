use super::*;
use crate::db::{
    MetadataStore,
    test_support::fixtures::{repository, store_with_repositories, user},
};
use crate::error::PostgresErrorKind;
use scope_domain::{
    account::{ExternalIdentity, deletion::CLERK_USER_DELETION_TOMBSTONE_SECS},
    repository::collaboration::RepositoryMember,
    views::ViewId,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn member(repo: &str, user_id: &str) -> RepositoryMember {
    RepositoryMember {
        repo_id: repo.into(),
        user_id: user_id.into(),
        permissions:
            scope_domain::repository::collaboration::RepositoryMemberPermissions::read_only(
                scope_domain::views::ViewId::parse("private").unwrap(),
            ),
        created_at_unix: 1,
        updated_at_unix: 1,
    }
}

async fn query_json(store: &MetadataStore, sql: &str) -> Value {
    let row = store
        .db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!("SELECT to_jsonb(({sql})) AS value"),
        ))
        .await
        .unwrap()
        .unwrap();
    row.try_get::<Value>("", "value").unwrap()
}

const CONTRIBUTIONS: &str = r#"
    INSERT INTO scope_git_fetch_advertisements
        (repo_id, visibility_fingerprint, view_id, reader_id, head_oid, requests, expires_at_unix)
        VALUES ('owner/shared', 'visibility', 'private', 'leaver', repeat('a', 40), NULL, 999);
    INSERT INTO scope_auth_identities VALUES ('clerk', 'user_clerk_leaver', 'leaver');
    INSERT INTO scope_cli_sessions
        (id, token_hash, user_id, label, created_at_unix, expires_at_unix, token_issued_at_unix)
        VALUES ('cli', repeat('f', 64), 'leaver', 'laptop', 1, 999, 1);
    INSERT INTO scope_cli_session_retired_tokens VALUES (repeat('e', 64), 'cli', 1);
    INSERT INTO scope_requests (id, repo_id, name, author_user_id, author_role, audience,
        base_kind, review_base_oid, base_version, stack_status, stack_depth,
        main_ancestor_oid, head_oid, title, description_markdown, activity_version,
        submitted_at_unix, closed_at_unix, closed_by_user_id, merged_at_unix,
        merged_by_user_id, merged_head_oid, merged_main_oid, created_at_unix, updated_at_unix)
    VALUES
        ('authored', 'owner/shared', 'authored', 'leaver', 'Member', 'private', 'Main', repeat('a', 40), 1, 'main', 1, repeat('a', 40),
            repeat('b', 40), 'Authored', '', 2, 2, 3, 'leaver', NULL, NULL, NULL, NULL, 1, 3),
        ('merged', 'owner/shared', 'merged', 'owner', 'Owner', 'private', 'Main', repeat('a', 40), 1, 'main', 1, repeat('a', 40),
            repeat('b', 40), 'Merged', '', 2, 2, NULL, NULL, 3, 'leaver', repeat('b', 40),
            repeat('c', 40), 1, 3),
        ('open', 'owner/shared', 'open', 'owner', 'Owner', 'private', 'Main', repeat('a', 40), 1, 'main', 1, repeat('a', 40),
            repeat('b', 40), 'Open', '', 2, 2, NULL, NULL, NULL, NULL, NULL, NULL, 1, 3);
    INSERT INTO scope_request_events (id, request_id, actor_user_id, kind, position, payload,
        created_at_unix)
        VALUES ('event', 'authored', 'leaver', 'Closed',
            2, jsonb_build_object('Closed', jsonb_build_object('head_oid', repeat('b', 40))), 3);
    INSERT INTO scope_request_revisions (id, request_id, position, actor_user_id, old_head_oid,
        new_head_oid, main_ancestor_oid, base_kind, review_base_oid, base_version, rewrote_history, created_at_unix)
        VALUES ('revision', 'open', 1, 'leaver', repeat('a', 40), repeat('b', 40),
            repeat('a', 40), 'Main', repeat('a', 40), 1, FALSE, 2);
    INSERT INTO scope_request_discussions (id, request_id, opened_position, last_activity_position,
        author_user_id, body_markdown, status, client_discussion_id, created_at_unix)
        VALUES ('discussion', 'merged', 1, 2, 'leaver', 'Looks good', 'Open', 'client', 2);
    INSERT INTO scope_request_discussion_replies (id, discussion_id, position, author_user_id,
        body_markdown, client_reply_id, created_at_unix)
        VALUES ('reply', 'discussion', 2, 'leaver', 'Thanks', 'client', 3);
    INSERT INTO scope_request_ratings (id, request_id, rater_user_id, subject_user_id, score,
        reason, created_at_unix)
        VALUES ('rating', 'merged', 'leaver', 'owner', 5, 'Clear', 4);
    INSERT INTO scope_request_invitees VALUES ('authored', 'guest', 'leaver', 2);
    INSERT INTO scope_request_claims VALUES ('open', 'leaver', 2, 2);
    INSERT INTO scope_repository_invites (id, repo_id, invited_email, invited_email_normalized,
        permissions, invited_by_user_id, created_at_unix, updated_at_unix, expires_at_unix,
        accepted_by_user_id, accepted_at_unix)
        VALUES ('invite', 'owner/shared', 'Leaver@scope.test', 'leaver@scope.test',
            '{"can_push": false, "can_change_file_visibility": false, "view": "private"}', 'owner', 1, 1, 999,
            'leaver', 2);
    INSERT INTO scope_request_auto_merge_intents (id, repo_id, repository_incarnation_id,
        request_id, revision_id, head_oid, actor_user_id, status, created_position,
        next_attempt_at_unix, created_at_unix, updated_at_unix)
        VALUES ('intent', 'owner/shared', 'repoi_owner_shared', 'open', 'revision',
            repeat('b', 40), 'leaver', 'Active', 2, 3, 3, 3);
"#;

#[tokio::test]
async fn deleting_an_account_keeps_its_work_in_other_repositories() {
    let owner = user("owner", "owner");
    let leaver = user("leaver", "leaver");
    let mut shared = repository(&owner, "shared", ViewId::parse("private").unwrap());
    shared.collaboration.members = vec![
        member("owner/shared", "leaver"),
        member("owner/shared", "guest"),
    ];
    let shared_version = shared.record.change_version;
    let store = store_with_repositories([
        shared,
        repository(&leaver, "solo", ViewId::parse("private").unwrap()),
    ]);
    store.db.execute_unprepared(CONTRIBUTIONS).await.unwrap();

    let deleted = store.auth().delete_account("leaver", 10).await.unwrap();

    assert_eq!(deleted.deleted_repositories.len(), 1);
    assert_eq!(
        deleted.deleted_repositories[0].incarnation.repository_id(),
        "leaver/solo"
    );
    assert_eq!(deleted.changed_repositories.len(), 1);
    assert_eq!(
        deleted.changed_repositories[0].change_version,
        shared_version + 1
    );
    assert!(deleted.contributed_repositories.is_empty());
    assert_eq!(
        deleted.stopped_auto_merges,
        [scope_domain::requests::StoppedAutoMergeIntent {
            repository_incarnation_id: "repoi_owner_shared".into(),
            request_id: "open".into(),
            reason: scope_domain::requests::RequestAutoMergeStopReason::AccessRevoked,
        }]
    );
    let survivors = query_json(
        &store,
        r#"jsonb_build_object(
            'requests', (SELECT jsonb_agg(jsonb_build_array(id, author_user_id, closed_by_user_id,
                merged_by_user_id) ORDER BY id) FROM scope_requests),
            'event', (SELECT actor_user_id FROM scope_request_events WHERE id = 'event'),
            'stopped', (SELECT jsonb_build_array(kind, actor_user_id) FROM scope_request_events
                WHERE kind = 'AutoMergeStopped'),
            'revision', (SELECT actor_user_id FROM scope_request_revisions),
            'discussion', (SELECT author_user_id FROM scope_request_discussions),
            'reply', (SELECT author_user_id FROM scope_request_discussion_replies),
            'invitee', (SELECT jsonb_build_array(user_id, invited_by_user_id)
                FROM scope_request_invitees),
            'members', (SELECT jsonb_agg(user_id) FROM scope_repository_members),
            'repositories', (SELECT jsonb_agg(id) FROM scope_repositories),
            'personal', (SELECT count(*) FROM scope_request_ratings)
                + (SELECT count(*) FROM scope_request_claims)
                + (SELECT count(*) FROM scope_request_auto_merge_intents)
                + (SELECT count(*) FROM scope_repository_invites)
                + (SELECT count(*) FROM scope_auth_identities)
                + (SELECT count(*) FROM scope_cli_sessions)
                + (SELECT count(*) FROM scope_cli_session_retired_tokens)
                + (SELECT count(*) FROM scope_git_fetch_advertisements WHERE reader_id = 'leaver')
                + (SELECT count(*) FROM scope_users WHERE id = 'leaver'),
            'clerk', (SELECT jsonb_agg(clerk_user_id) FROM scope_clerk_user_deletions)
        )"#,
    )
    .await;
    assert_eq!(
        survivors,
        json!({
            "requests": [
                ["authored", null, null, null],
                ["merged", "owner", null, null],
                ["open", "owner", null, null],
            ],
            "event": null,
            "stopped": ["AutoMergeStopped", null],
            "revision": null,
            "discussion": null,
            "reply": null,
            "invitee": ["guest", null],
            "members": ["guest"],
            "repositories": ["owner/shared"],
            "personal": 0,
            "clerk": ["user_clerk_leaver"],
        })
    );

    let merged = store
        .requests()
        .request_for_tests("merged")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(merged.merged_by_user_id(), None);
    assert!(merged.merged_at_unix().is_some());
    let cleanups = store
        .cleanup()
        .pending_repo_storage_cleanups_for_tests()
        .await
        .unwrap();
    assert_eq!(cleanups.len(), 1);
    assert_eq!(cleanups[0].repo_name, "solo");

    let leftover_email = query_json(
        &store,
        r#"(SELECT coalesce(jsonb_agg(c.relname), '[]') FROM pg_class c
            JOIN pg_namespace n ON n.oid = c.relnamespace
            WHERE n.nspname = current_schema() AND c.relkind = 'r'
              AND (xpath('/row/c/text()', query_to_xml(format(
                  'SELECT count(*) AS c FROM %I t WHERE t::text ILIKE %L',
                  c.relname, '%leaver@scope.test%'), false, true, '')))[1]::text::int > 0)"#,
    )
    .await;
    assert_eq!(leftover_email, json!([]));

    assert!(
        store
            .auth()
            .resolve_existing_clerk_user(&ExternalIdentity {
                provider: "clerk".into(),
                subject: "user_clerk_leaver".into(),
                email: Some(leaver.email.clone()),
                email_verified: true,
            })
            .await
            .unwrap()
            .is_none()
    );

    let refused = store
        .auth()
        .resolve_clerk_user(&ExternalIdentity {
            provider: "clerk".into(),
            subject: "user_clerk_leaver".into(),
            email: Some(leaver.email.clone()),
            email_verified: true,
        })
        .await
        .unwrap_err();
    assert_eq!(refused.kind, PostgresErrorKind::Unauthenticated);
}

#[tokio::test]
async fn deleting_an_account_removes_its_drafts_keeps_the_asks_and_announces_its_contributions() {
    let owner = user("owner", "owner");
    let leaver = user("leaver", "leaver");
    let store = store_with_repositories([
        repository(&owner, "public", ViewId::parse("public").unwrap()),
        repository(&owner, "linked", ViewId::parse("private").unwrap()),
        repository(&leaver, "solo", ViewId::parse("private").unwrap()),
    ]);
    store
        .db
        .execute_unprepared(
            "INSERT INTO scope_github_connections (repo_id, installation_id,
                github_repository_id, github_full_name, connected_by_user_id,
                connected_at_unix, status)
            VALUES ('owner/linked', 7, 42, 'octo/linked', 'leaver', 1, 'Connected')",
        )
        .await
        .unwrap();
    store
        .db
        .execute_unprepared(
            "INSERT INTO scope_requests (id, repo_id, name, author_user_id, author_role, audience,
        base_kind, review_base_oid, base_version, stack_status, stack_depth,
                main_ancestor_oid, head_oid, title, description_markdown, activity_version,
                submitted_at_unix, created_at_unix, updated_at_unix)
            VALUES
                ('submitted', 'owner/public', 'submitted', 'leaver', 'Public', 'public', 'Main', repeat('a', 40), 1, 'main', 1,
                    repeat('a', 40), repeat('b', 40), 'Submitted', '', 1, 2, 1, 2),
                ('draft', 'owner/public', 'draft', 'leaver', 'Public', 'public', 'Main', repeat('a', 40), 1, 'main', 1,
                    repeat('a', 40), repeat('b', 40), 'Draft', '', 1, NULL, 1, 1);
            INSERT INTO scope_github_accounts VALUES (7, 'asker', 'User', NULL, 1);
            INSERT INTO scope_requests (id, repo_id, name, author_user_id, author_role, audience,
                base_kind, review_base_oid, base_version, stack_status, stack_depth,
                main_ancestor_oid, head_oid, pushed_at_unix, title, description_markdown,
                activity_version, ask_number, asker_github_user_id, github_issue_number,
                ask_source_url, ask_text_markdown, asked_at_unix, created_at_unix, updated_at_unix)
            VALUES ('asked', 'owner/public', 'fix-thing', 'leaver', 'Member', 'public', 'Main',
                repeat('a', 40), 1, 'main', 1, repeat('a', 40), repeat('b', 40), 1, 'Asked', '',
                1, 1, 7, 7, 'https://github.com/octo/public/issues/7', '', 1, 1, 1);
            INSERT INTO scope_request_events (id, request_id, actor_user_id, kind, position,
                payload, created_at_unix)
            VALUES ('pushed', 'asked', 'leaver', 'RevisionPushed', 1,
                jsonb_build_object('RevisionPushed', jsonb_build_object(
                    'old_head_oid', repeat('a', 40), 'new_head_oid', repeat('b', 40),
                    'note', NULL)), 1);
            INSERT INTO scope_request_revisions (id, request_id, position, actor_user_id,
                old_head_oid, new_head_oid, main_ancestor_oid, base_kind, review_base_oid,
                base_version, rewrote_history, created_at_unix)
            VALUES ('asked-revision', 'asked', 1, 'leaver', repeat('a', 40), repeat('b', 40),
                repeat('a', 40), 'Main', repeat('a', 40), 1, FALSE, 1);
            INSERT INTO scope_request_invitees VALUES ('asked', 'owner', 'leaver', 1);
            INSERT INTO scope_git_pool_packs (id, repo_id, request_id, head_oid, prerequisites,
                sealed_pack, created_at_unix, request_position)
            VALUES ('pack', 'owner/public', 'asked', repeat('b', 40), '{}', '\\x00', 1, 1);
            INSERT INTO scope_requests (id, repo_id, author_role, audience, title,
                description_markdown, activity_version, ask_number, asker_github_user_id,
                github_issue_number, ask_source_url, ask_text_markdown, asked_at_unix,
                closed_at_unix, close_reason, close_named_request_id, created_at_unix,
                updated_at_unix)
            VALUES ('duplicate', 'owner/public', 'Public', 'public', 'Duplicate', '',
                1, 2, 7, 8, 'https://github.com/octo/public/issues/8', '', 1, 2, 'duplicate',
                'asked', 1, 2);
            INSERT INTO scope_request_links VALUES
                ('asked', 'submitted', 1), ('submitted', 'asked', 1), ('draft', 'asked', 1)",
        )
        .await
        .unwrap();

    let deleted = store.auth().delete_account("leaver", 10).await.unwrap();

    assert!(deleted.changed_repositories.is_empty());
    assert_eq!(
        deleted
            .contributed_repositories
            .iter()
            .map(|incarnation| incarnation.repository_id())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["owner/linked", "owner/public"])
    );
    assert_eq!(
        query_json(
            &store,
            "SELECT jsonb_agg(connected_by_user_id) FROM scope_github_connections"
        )
        .await,
        json!([null])
    );
    assert_eq!(
        query_json(
            &store,
            "SELECT jsonb_agg(jsonb_build_array(id, author_user_id) ORDER BY id)
               FROM scope_requests"
        )
        .await,
        json!([["asked", null], ["duplicate", null], ["submitted", null]])
    );
    assert_eq!(
        query_json(
            &store,
            "SELECT jsonb_build_array(
                (SELECT jsonb_agg(jsonb_build_array(resolving_request_id, resolved_request_id)
                            ORDER BY resolving_request_id)
                   FROM scope_request_links),
                (SELECT close_named_request_id FROM scope_requests WHERE id = 'duplicate'))"
        )
        .await,
        json!([[["asked", "submitted"], ["submitted", "asked"]], "asked"])
    );
    assert_eq!(
        query_json(
            &store,
            "SELECT jsonb_build_array(name IS NULL AND head_oid IS NULL AND pushed_at_unix IS NULL,
                (SELECT jsonb_agg(kind) FROM scope_request_events WHERE request_id = 'asked'),
                (SELECT count(*) FROM scope_request_revisions WHERE request_id = 'asked')
                    + (SELECT count(*) FROM scope_request_invitees WHERE request_id = 'asked')
                    + (SELECT count(*) FROM scope_git_pool_packs WHERE request_id = 'asked'))
               FROM scope_requests WHERE id = 'asked'"
        )
        .await,
        json!([true, ["WorkReleased"], 0])
    );
    let asked = store
        .requests()
        .request_for_tests("asked")
        .await
        .unwrap()
        .unwrap();
    assert!(asked.awaits_change());
}

#[tokio::test]
async fn owning_a_repository_with_another_member_blocks_deletion() {
    let leaver = user("leaver", "leaver");
    let mut team = repository(&leaver, "team", ViewId::parse("private").unwrap());
    team.collaboration.members = vec![member("leaver/team", "friend")];
    let store = store_with_repositories([
        team,
        repository(&leaver, "solo", ViewId::parse("private").unwrap()),
    ]);

    let refused = store.auth().delete_account("leaver", 10).await.unwrap_err();

    let AccountDeletionError::SharedRepositories(shared) = refused else {
        panic!("expected a refusal, got {refused:?}");
    };
    assert_eq!(shared.repository_ids, ["leaver/team"]);
    let remaining = query_json(
        &store,
        "SELECT jsonb_build_array((SELECT count(*) FROM scope_users WHERE id = 'leaver'),
            (SELECT count(*) FROM scope_repositories))",
    )
    .await;
    assert_eq!(remaining, json!([1, 2]));
}

#[tokio::test]
async fn a_failed_clerk_deletion_waits_and_is_claimed_again() {
    let store = store_with_repositories([]);
    store
        .db
        .execute_unprepared(
            "INSERT INTO scope_clerk_user_deletions (clerk_user_id, next_attempt_at_unix,
                created_at_unix) VALUES ('user_clerk', 10, 10)",
        )
        .await
        .unwrap();
    let auth = store.auth();

    assert_eq!(
        auth.claim_due_clerk_user_deletions("first", 10, 130, 5)
            .await
            .unwrap(),
        ["user_clerk"]
    );
    assert!(
        auth.claim_due_clerk_user_deletions("second", 11, 131, 5)
            .await
            .unwrap()
            .is_empty()
    );
    auth.retry_clerk_user_deletion("user_clerk", "first", "Clerk answered 503", 12)
        .await
        .unwrap();
    assert!(
        auth.claim_due_clerk_user_deletions("second", 41, 161, 5)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        auth.claim_due_clerk_user_deletions("second", 42, 162, 5)
            .await
            .unwrap(),
        ["user_clerk"]
    );
    auth.complete_clerk_user_deletion("user_clerk", "first", 43)
        .await
        .unwrap();
    auth.complete_clerk_user_deletion("user_clerk", "second", 43)
        .await
        .unwrap();
    let completed = "SELECT jsonb_agg(completed_at_unix) FROM scope_clerk_user_deletions";
    assert_eq!(query_json(&store, completed).await, json!([43]));
    assert!(
        auth.claim_due_clerk_user_deletions("third", 10_000, 10_120, 5)
            .await
            .unwrap()
            .is_empty()
    );
    let tombstone_ends = 43 + CLERK_USER_DELETION_TOMBSTONE_SECS;
    auth.purge_completed_clerk_user_deletions(tombstone_ends - 1)
        .await
        .unwrap();
    assert_eq!(query_json(&store, completed).await, json!([43]));
    auth.purge_completed_clerk_user_deletions(tombstone_ends)
        .await
        .unwrap();
    assert_eq!(
        query_json(&store, "SELECT count(*) FROM scope_clerk_user_deletions").await,
        json!(0)
    );
}
