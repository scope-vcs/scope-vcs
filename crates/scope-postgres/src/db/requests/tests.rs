mod revision_locks;
mod state_reads;

use super::super::MetadataStore;
use super::*;
use crate::db::statement;
use scope_domain::{
    account::UserAccount,
    repository::{RepoLifecycleState, Repository},
    requests::{
        CloseRequestMutation, RecordRequestRevisionInput, RequestActorRole,
        RequestRevisionGitFacts, RequestState,
    },
    views::{ViewId, ZoneId},
};

#[tokio::test]
async fn revision_window_bounds_recent_rows_and_keeps_an_explicit_older_revision() {
    let store = postgres_store();
    start_public_request(&store).await;

    let mut old_head = "head".to_string();
    let mut revision_ids = Vec::new();
    for number in 1..=3 {
        let new_head = format!("head_{number}");
        let mutation = store
            .requests()
            .record_request_revision(RecordRequestRevisionInput {
                new_base: None,
                new_base_stack_depth: None,
                request_id: "req_1".to_string(),
                actor_user_id: "user_public".to_string(),
                expected_old_head_oid: Some(old_head),
                new_head_oid: new_head.clone(),
                git_facts: RequestRevisionGitFacts {
                    contains_old_head: true,
                    contained_main_oid: None,
                    contained_main_descends_from_base: false,
                },
                event_id: format!("revision_event_{number}"),
                body: None,
                now_unix: 3 + number,
            })
            .await
            .unwrap();
        old_head = new_head;
        revision_ids.push(mutation.revision.id);
    }

    let ids = ["req_1".to_owned()];
    let stat = scope_domain::requests::RevisionDiffStat::recorded(
        scope_domain::requests::DiffStat {
            additions: 1,
            deletions: 0,
            changed_files: 1,
        },
        None,
    );
    for (index, current) in [(0, None), (2, Some(&stat))] {
        crate::db::request_diff_stats::insert_diff_stat(
            store.db.as_ref(),
            &revision_ids[index],
            &stat,
        )
        .await
        .unwrap();
        let stats = store
            .requests()
            .current_request_diff_stats(&ids)
            .await
            .unwrap();
        assert_eq!(stats.get("req_1"), current);
    }

    let window = store
        .requests()
        .request_revision_window("req_1", Some(&revision_ids[0]), 1)
        .await
        .unwrap();
    assert!(window.has_earlier_revisions);
    assert_eq!(
        window
            .revisions
            .iter()
            .map(|revision| revision.id.as_str())
            .collect::<Vec<_>>(),
        [revision_ids[0].as_str(), revision_ids[2].as_str()]
    );
}

#[tokio::test]
async fn rewritten_revision_moves_the_stored_request_base() {
    let store = postgres_store();
    start_public_request(&store).await;

    let mutation = store
        .requests()
        .record_request_revision(RecordRequestRevisionInput {
            new_base: None,
            new_base_stack_depth: None,
            request_id: "req_1".to_string(),
            actor_user_id: "user_public".to_string(),
            expected_old_head_oid: Some("head".to_string()),
            new_head_oid: "rebased".to_string(),
            git_facts: RequestRevisionGitFacts {
                contains_old_head: false,
                contained_main_oid: Some("newer-main".to_string()),
                contained_main_descends_from_base: true,
            },
            event_id: "event_rebased".to_string(),
            body: None,
            now_unix: 4,
        })
        .await
        .unwrap();

    let request = store
        .requests()
        .request_for_tests("req_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(request.change().unwrap().main_ancestor_oid, "newer-main");
    assert_eq!(request.change().unwrap().head_oid, "rebased");
    let revision = store
        .requests()
        .request_revision("req_1", &mutation.revision.id)
        .await
        .unwrap()
        .unwrap();
    assert!(revision.rewrote_history);
    assert_eq!(revision.main_ancestor_oid, "newer-main");
    assert_eq!(
        scope_domain::requests::RequestComparison::push(
            &revision,
            ViewId::parse("private").unwrap()
        )
        .membership()
        .excluded_ancestor_oids(),
        vec!["newer-main"]
    );
}

#[tokio::test]
async fn discussion_replies_are_read_as_flat_chronological_pages() {
    let store = postgres_store();
    start_public_request(&store).await;
    let discussion = crate::db::test_support::request_fixtures::discussion_created(
        &store.requests(),
        scope_domain::requests::CreateRequestDiscussionInput {
            request_id: "req_1".to_string(),
            id: "discussion_tree".to_string(),
            actor_user_id: "user_public".to_string(),
            client_discussion_id: "client_tree".to_string(),
            body_markdown: "Tree shape".to_string(),
            anchor: None,
            now_unix: 10,
        },
    )
    .await;
    for (id, parent, time) in [
        ("root_a", None, 11),
        ("root_b", None, 12),
        ("child_a", Some("root_a"), 13),
        ("child_b", Some("root_a"), 14),
        ("grandchild", Some("child_a"), 15),
    ] {
        create_test_reply(&store, &discussion.discussion.id, id, parent, time).await;
    }

    let summary = store
        .requests()
        .request_discussion("req_1", &discussion.discussion.id, Some("user_public"))
        .await
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(summary.reply_count, 5);
    assert_eq!(summary.latest_replies.len(), 3);
    assert_eq!(
        summary
            .latest_replies
            .iter()
            .map(|model| model.reply.id.as_str())
            .collect::<Vec<_>>(),
        ["child_a", "child_b", "grandchild"]
    );
    assert_eq!(
        summary
            .latest_replies
            .iter()
            .find(|model| model.reply.id == "child_a")
            .unwrap()
            .reply_to
            .as_ref()
            .unwrap()
            .id,
        "root_a"
    );
    assert_eq!(
        summary
            .latest_replies
            .iter()
            .find(|model| model.reply.id == "grandchild")
            .unwrap()
            .reply_to
            .as_ref()
            .unwrap()
            .body_markdown,
        "Reply child_a"
    );
    assert_eq!(
        summary.read_through_position,
        summary.discussion.last_activity_position
    );

    let (newest, _) = store
        .requests()
        .request_discussion_replies(&discussion.discussion.id, None, 3)
        .await
        .unwrap();
    assert_eq!(
        newest
            .iter()
            .map(|model| model.reply.id.as_str())
            .collect::<Vec<_>>(),
        ["child_a", "child_b", "grandchild"]
    );
    let (older, _) = store
        .requests()
        .request_discussion_replies(&discussion.discussion.id, Some(newest[0].reply.position), 3)
        .await
        .unwrap();
    assert_eq!(
        older
            .iter()
            .map(|model| model.reply.id.as_str())
            .collect::<Vec<_>>(),
        ["root_a", "root_b"]
    );
}

#[tokio::test]
async fn close_open_request_persists_exact_closer() {
    let store = postgres_store();
    let mut request = store
        .requests()
        .start_request(public_start_input())
        .await
        .unwrap()
        .request;
    request = scope_domain::requests::Request::restore(scope_domain::requests::StoredRequest {
        lifecycle: scope_domain::requests::RequestLifecycle {
            submitted_at_unix: Some(3),
            ..request.lifecycle().clone()
        },
        updated_at_unix: 3,
        ..request.stored()
    })
    .unwrap();
    save_request_row(store.db.as_ref(), &request).await.unwrap();
    store
        .requests()
        .add_request_invitee(crate::db::AddRequestInviteeCommand {
            request_id: request.id.clone(),
            actor_user_id: "user_public".to_string(),
            target_handle: "guest".to_string(),
            now_unix: 3,
        })
        .await
        .unwrap();
    assert_eq!(
        store
            .requests()
            .request_invitees(&request.id)
            .await
            .unwrap()
            .len(),
        1
    );

    let mutation = crate::db::test_support::request_fixtures::closed(
        &store.requests(),
        scope_domain::requests::CloseRequestInput {
            actor_is_maintainer: true,
            reason: None,
            request_id: request.id.clone(),
            actor_user_id: request.author_user_id.clone().unwrap(),
            event_id: "event_closed".to_string(),
            now_unix: 4,
        },
    )
    .await;

    assert!(matches!(mutation, CloseRequestMutation::Closed { .. }));
    let stored = store
        .requests()
        .request_for_tests("req_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.state(), RequestState::Closed);
    assert_eq!(stored.closed_at_unix(), Some(4));
    assert_eq!(stored.closed_by_user_id(), Some("user_public"));
    assert!(
        store
            .requests()
            .request_invitees(&request.id)
            .await
            .unwrap()
            .is_empty()
    );
}

pub(crate) fn native_main(head_seq: u64) -> String {
    let zone = ZoneId::parse("public").unwrap();
    scope_vcs::native_main_oid("repoi_test", [(&zone, head_seq, None)]).unwrap()
}

pub(crate) async fn set_native_main(conn: &impl sea_orm::ConnectionTrait, head_seq: u64) -> String {
    conn.execute_raw(statement(
        "INSERT INTO scope_vcs_zone_frontiers
            (repo_id, zone_id, head_seq, last_repo_seq, updated_at_unix)
         VALUES ('owner/repo', 'public', $1, $1, 1)
         ON CONFLICT (repo_id, zone_id)
         DO UPDATE SET head_seq = excluded.head_seq, last_repo_seq = excluded.last_repo_seq",
        [i64::try_from(head_seq).unwrap().into()],
    ))
    .await
    .unwrap();
    native_main(head_seq)
}

pub(crate) fn postgres_store() -> MetadataStore {
    let target = super::super::TestDatabaseTarget::required().unwrap();
    let store = MetadataStore::connect_fresh_for_tests(&target).unwrap();
    store
        .admin()
        .seed_catalog_for_tests(catalog_with_repo())
        .unwrap();
    store
}

fn catalog_with_repo() -> crate::db::CatalogFixture {
    let owner = UserAccount {
        id: "user_owner".to_string(),
        handle: "owner".to_string(),
        email: "owner@example.com".to_string(),
        email_verified: true,
    };
    let public_user = UserAccount {
        id: "user_public".to_string(),
        handle: "public".to_string(),
        email: "public@example.com".to_string(),
        email_verified: true,
    };
    let guest = UserAccount {
        id: "user_guest".to_string(),
        handle: "guest".to_string(),
        email: "guest@example.com".to_string(),
        email_verified: true,
    };
    let mut repo = Repository::new(
        &owner,
        "repo",
        ZoneId::parse("public").unwrap(),
        "repoi_test",
    )
    .unwrap();
    repo.record.lifecycle_state = RepoLifecycleState::Ready;

    let mut catalog = crate::db::CatalogFixture::default();
    catalog.users.insert(owner.id.clone(), owner);
    catalog.users.insert(public_user.id.clone(), public_user);
    catalog.users.insert(guest.id.clone(), guest);
    catalog.repositories.insert(repo.record.id.clone(), repo);
    catalog
}

pub(crate) async fn start_public_request(store: &MetadataStore) {
    store
        .requests()
        .start_request(public_start_input())
        .await
        .unwrap();
    store
        .requests()
        .record_working_request_upload(public_upload_input())
        .await
        .unwrap();
}

async fn create_test_reply(
    store: &MetadataStore,
    discussion_id: &str,
    id: &str,
    parent_id: Option<&str>,
    now_unix: u64,
) {
    crate::db::test_support::request_fixtures::replied(
        &store.requests(),
        scope_domain::requests::CreateRequestDiscussionReplyInput {
            request_id: "req_1".to_string(),
            discussion_id: discussion_id.to_string(),
            id: id.to_string(),
            actor_user_id: "user_public".to_string(),
            client_reply_id: format!("client_{id}"),
            body_markdown: format!("Reply {id}"),
            reply_to_reply_id: parent_id.map(str::to_string),
            now_unix,
        },
        false,
    )
    .await;
}

pub(crate) fn public_start_input() -> StartRequestInput {
    StartRequestInput {
        id: "req_1".to_string(),
        repo_id: "owner/repo".to_string(),
        name: "fix-parser".to_string(),
        author_user_id: "user_public".to_string(),
        title: Some("Fix parser crash".to_string()),
        author_role: RequestActorRole::Public,
        author_view: ViewId::parse("public").unwrap(),
        view: ViewId::parse("public").unwrap(),
        base: scope_domain::requests::RequestBase::Main {
            review_base_oid: "base".to_string(),
        },
        main_ancestor_oid: "base".to_string(),
        event_id: "event_started".to_string(),
        now_unix: 2,
    }
}

pub(crate) fn public_upload_input() -> RecordWorkingRequestUploadInput {
    RecordWorkingRequestUploadInput {
        request_id: "req_1".to_string(),
        actor_user_id: "user_public".to_string(),
        expected_old_head_oid: None,
        new_head_oid: "head".to_string(),
        now_unix: 3,
    }
}
