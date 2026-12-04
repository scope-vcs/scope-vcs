use super::*;
use crate::db::{
    MetadataStore, RequestListPageQuery, RequestQueuePageQuery,
    request_access::repo_by_id,
    request_navigation::navigation,
    requests::tests::{postgres_store, start_public_request},
};
use scope_domain::{
    github::account::GitHubAccountType,
    repository::access::RepositoryAccess,
    requests::{
        RecordRequestRevisionInput, RequestAsk, RequestAskOrigin, RequestQueueSection,
        RequestRevisionGitFacts, RequestSearch, RequestWorkInput, request_ask_handle,
        start_request_work,
    },
    views::{ViewId, Views},
};

fn command() -> OpenRequestFromAskCommand {
    OpenRequestFromAskCommand {
        input: OpenRequestFromAskInput {
            id: "req_ask".to_string(),
            repo_id: "owner/repo".to_string(),
            title: "Login times out after 30 seconds".to_string(),
            ask: RequestAsk {
                number: 0,
                origin: RequestAskOrigin::GitHubIssue {
                    github_account_id: 7,
                    github_issue_number: 142,
                    source_url: "https://github.com/owner/repo/issues/142".to_string(),
                },
                text_markdown: "Sign-in gives up before the server answers.".to_string(),
                asked_at_unix: 1,
            },
            view: ViewId::parse("public").unwrap(),
            event_id: "event_asked".to_string(),
            now_unix: 5,
        },
        asker: GitHubAccount::new(7, "tomasz-k", GitHubAccountType::User, None).unwrap(),
    }
}

async fn queued_ids(store: &MetadataStore, section: RequestQueueSection) -> Vec<String> {
    queued_ids_for(store, section, "user_owner").await
}

async fn queued_ids_for(
    store: &MetadataStore,
    section: RequestQueueSection,
    viewer_user_id: &str,
) -> Vec<String> {
    queued_ids_matching(store, section, viewer_user_id, None).await
}

async fn searched_ids(store: &MetadataStore, search: &str) -> Vec<String> {
    let search = RequestSearch::parse(search);
    queued_ids_matching(
        store,
        RequestQueueSection::Active,
        "user_owner",
        search.as_ref(),
    )
    .await
}

async fn queued_ids_matching(
    store: &MetadataStore,
    section: RequestQueueSection,
    viewer_user_id: &str,
    search: Option<&RequestSearch>,
) -> Vec<String> {
    let repo = repo_by_id(store.db.as_ref(), "owner/repo", viewer_user_id)
        .await
        .unwrap();
    store
        .requests()
        .request_queue_page(RequestQueuePageQuery {
            repo_id: "owner/repo",
            section,
            viewer_user_id: Some(viewer_user_id),
            access: repo.access,
            views: &repo.views,
            request_views: None,
            search,
            after: None,
            limit: 10,
            now_unix: 9,
        })
        .await
        .unwrap()
        .rows
        .into_iter()
        .map(|row| row.request.id)
        .collect()
}

#[tokio::test]
async fn an_asked_request_is_listed_for_every_reader_and_queued_only_for_its_worker() {
    let store = postgres_store();
    let requests = store.requests();
    start_public_request(&store).await;
    let opened = requests.open_request_from_ask(command()).await.unwrap();

    let listed = requests
        .request_list_page(RequestListPageQuery {
            repo_id: "owner/repo",
            viewer_user_id: None,
            access: RepositoryAccess::anonymous(&scope_domain::views::Views::builtin()),
            views: &Views::builtin(),
            after_id: None,
            name: None,
            limit: 10,
        })
        .await
        .unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|row| (row.id.as_str(), row.awaits_change))
            .collect::<Vec<_>>(),
        [("req_ask", true)]
    );
    for section in [RequestQueueSection::Active, RequestQueueSection::Unclaimed] {
        assert!(queued_ids(&store, section).await.is_empty(), "{section:?}");
    }

    let tx = requests
        .begin_request("req_ask", "user_owner")
        .await
        .unwrap();
    let taken = start_request_work(
        tx.request().clone(),
        tx.actor(),
        false,
        RequestWorkInput {
            request_id: "req_ask".to_string(),
            actor_user_id: "user_owner".to_string(),
            event_id: "event_work".to_string(),
            now_unix: 6,
        },
    )
    .unwrap();
    tx.save_work_change(&taken).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        queued_ids(&store, RequestQueueSection::Active).await,
        ["req_ask"]
    );

    let stored = requests
        .request_by_github_issue_number("owner/repo", 142)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.ask, opened.request.ask);
    assert_eq!(stored.author_user_id.as_deref(), Some("user_owner"));
    let handle = request_ask_handle(stored.ask.as_ref().unwrap().number);
    for search in [handle.as_str(), "#142", "gh-142", "gives up before"] {
        assert_eq!(searched_ids(&store, search).await, ["req_ask"], "{search}");
    }
    for search in ["r-999", "gh-999", "nothing like this"] {
        assert!(searched_ids(&store, search).await.is_empty(), "{search}");
    }
    assert_eq!(
        requests
            .request_asker(&stored)
            .await
            .unwrap()
            .unwrap()
            .login,
        "tomasz-k"
    );

    let parent_head = "a".repeat(40);
    let pin = requests
        .record_request_revision(RecordRequestRevisionInput {
            new_base: None,
            new_base_stack_depth: None,
            request_id: "req_1".to_string(),
            actor_user_id: "user_public".to_string(),
            expected_old_head_oid: Some("head".to_string()),
            new_head_oid: parent_head.clone(),
            git_facts: RequestRevisionGitFacts {
                contains_old_head: true,
                contained_main_oid: None,
                contained_main_descends_from_base: false,
            },
            event_id: "event_parent_revision".to_string(),
            body: None,
            now_unix: 4,
        })
        .await
        .unwrap()
        .revision
        .id;
    store
        .admin()
        .execute_for_tests(&format!(
            "UPDATE scope_requests SET submitted_at_unix = 4 WHERE id = 'req_1';
             UPDATE scope_requests
                SET name = 'login-timeout', head_oid = 'draft-head', pushed_at_unix = 6,
                    main_ancestor_oid = 'base', base_version = 1,
                    base_kind = 'Request', review_base_oid = '{parent_head}',
                    parent_request_id = 'req_1', parent_revision_id = '{pin}',
                    parent_head_oid = '{parent_head}', stack_status = 'waiting_for_parent',
                    stack_depth = 2
              WHERE id = 'req_ask'"
        ))
        .await
        .unwrap();
    let parent = requests.request_by_id("req_1").await.unwrap().unwrap();
    store
        .admin()
        .execute_for_tests(
            "INSERT INTO scope_users VALUES ('user_invited', 'invited', 'invited@scope.test', TRUE);
             INSERT INTO scope_request_invitees VALUES ('req_ask', 'user_invited', 'user_owner', 6)",
        )
        .await
        .unwrap();
    for (viewer, reads_change) in [
        (None, false),
        (Some("user_public"), false),
        (Some("user_invited"), true),
        (Some("user_owner"), true),
    ] {
        let repository = repository_access(store.db.as_ref(), "owner/repo", viewer)
            .await
            .unwrap()
            .unwrap();
        let (_, children) = navigation(store.db.as_ref(), &repository, viewer, &parent, None, 10)
            .await
            .unwrap();
        assert_eq!(
            children
                .requests
                .iter()
                .map(|node| (node.id.as_str(), node.head_oid.as_str()))
                .collect::<Vec<_>>(),
            if reads_change {
                vec![("req_ask", "draft-head")]
            } else {
                Vec::new()
            },
            "{viewer:?}"
        );
        let listed = requests
            .request_list_page(RequestListPageQuery {
                repo_id: "owner/repo",
                viewer_user_id: viewer,
                access: repository.access.clone(),
                views: &repository.views,
                after_id: None,
                name: Some("login-timeout"),
                limit: 10,
            })
            .await
            .unwrap();
        assert_eq!(
            listed
                .iter()
                .map(|row| (
                    row.viewer_reads_change,
                    row.change.as_ref().unwrap().head_oid.as_str(),
                    row.change.as_ref().unwrap().base.parent_request_id(),
                    row.change.as_ref().unwrap().stack_depth
                ))
                .collect::<Vec<_>>(),
            [if reads_change {
                (true, "draft-head", Some("req_1"), 2)
            } else {
                (false, "base", None, 1)
            }],
            "{viewer:?}"
        );
    }

    let mut stacked = crate::db::requests::tests::public_start_input();
    stacked.id = "req_stacked".to_string();
    stacked.name = "on-the-draft".to_string();
    stacked.event_id = "event_stacked".to_string();
    stacked.base = scope_domain::requests::RequestBase::Request {
        request_id: "req_ask".to_string(),
        revision_id: "any".to_string(),
        head_oid: "draft-head".to_string(),
    };
    let error = requests.start_request(stacked).await.unwrap_err();
    assert_eq!(error.message, "parent request not found");

    store
        .admin()
        .execute_for_tests(
            "UPDATE scope_requests
                SET closed_at_unix = 7, closed_by_user_id = 'user_owner',
                    close_reason = 'not_planned', updated_at_unix = 7
              WHERE id = 'req_ask'",
        )
        .await
        .unwrap();
    assert_eq!(
        queued_ids_for(&store, RequestQueueSection::Done, "user_public").await,
        ["req_ask"]
    );

    let mut again = command();
    again.input.id = "req_ask_again".to_string();
    again.input.event_id = "event_asked_again".to_string();
    let error = requests.open_request_from_ask(again).await.unwrap_err();
    assert_eq!(error.message, "this GitHub issue already has a request");
}

#[tokio::test]
async fn native_asks_share_one_repo_numbering_and_count_against_their_public_asker() {
    let store = postgres_store();
    let requests = store.requests();
    start_public_request(&store).await;
    requests.open_request_from_ask(command()).await.unwrap();
    let ask = |index: usize| OpenNativeAskCommand {
        id: format!("req_native_{index}"),
        repo_id: "owner/repo".to_string(),
        asker_user_id: "user_public".to_string(),
        title: format!("Native ask {index}"),
        text_markdown: "Please.".to_string(),
        view: Some(ViewId::parse("public").unwrap()),
        event_id: format!("event_native_{index}"),
        now_unix: 6,
    };
    for index in 0..scope_domain::requests::PUBLIC_OPEN_ASK_LIMIT {
        let opened = requests.open_native_ask_request(ask(index)).await.unwrap();
        assert_eq!(opened.request.ask.unwrap().number, index as u64 + 2);
    }
    let error = requests
        .open_native_ask_request(ask(scope_domain::requests::PUBLIC_OPEN_ASK_LIMIT))
        .await
        .unwrap_err();
    assert!(
        error.message.contains("Asked requests"),
        "{}",
        error.message
    );

    let found = requests
        .request_by_ask_number("owner/repo", 2)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.id, "req_native_0");
    assert_eq!(found.change, None);
    assert_eq!(requests.request_asker(&found).await.unwrap(), None);
    assert_eq!(
        found.ask.unwrap().origin,
        RequestAskOrigin::Native {
            asker_user_id: Some("user_public".to_string())
        }
    );
    assert_eq!(
        requests
            .request_by_ask_number("owner/repo", u64::MAX)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        requests
            .request_by_github_issue_number("owner/repo", u64::MAX)
            .await
            .unwrap(),
        None
    );

    let mut private_for_public = ask(10);
    private_for_public.view = Some(ViewId::parse("private").unwrap());
    let error = requests
        .open_native_ask_request(private_for_public)
        .await
        .unwrap_err();
    assert_eq!(
        error.message,
        "public contributors can only create requests in the Public view"
    );

    store
        .admin()
        .execute_for_tests(
            "INSERT INTO scope_users (id, handle, email, email_verified)
                VALUES ('user_leaving', 'leaving', 'leaving@scope.test', TRUE)",
        )
        .await
        .unwrap();
    store
        .admin()
        .execute_for_tests(
            "INSERT INTO scope_requests (
                id, repo_id, name, author_user_id, author_role, audience, base_kind,
                review_base_oid, base_version, main_ancestor_oid, head_oid, stack_status,
                stack_depth, title, description_markdown, activity_version, created_at_unix,
                updated_at_unix
            ) VALUES (
                'req_legacy_r10', 'owner/repo', 'r-10', 'user_owner', 'Owner', 'private', 'Main',
                repeat('a',40), 1, repeat('a',40), repeat('b',40), 'main', 1,
                'Legacy branch', '', 1, 5, 5
            )",
        )
        .await
        .unwrap();
    let mut leaving = ask(9);
    leaving.asker_user_id = "user_leaving".to_string();
    let opened = requests.open_native_ask_request(leaving).await.unwrap();
    assert_eq!(opened.request.ask.unwrap().number, 11);
    store
        .admin()
        .execute_for_tests("DELETE FROM scope_users WHERE id = 'user_leaving'")
        .await
        .unwrap();
    let anonymized = requests
        .request_by_id(&opened.request.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        anonymized.ask.unwrap().origin,
        RequestAskOrigin::Native {
            asker_user_id: None
        }
    );
}

#[tokio::test]
async fn work_and_submission_return_a_set_aside_ask_with_new_activity() {
    let store = postgres_store();
    let requests = store.requests();
    start_public_request(&store).await;
    let mut repo = store
        .repositories()
        .repository_for_tests("owner/repo")
        .await
        .unwrap()
        .unwrap();
    repo.collaboration
        .members
        .push(scope_domain::repository::collaboration::RepositoryMember {
            repo_id: repo.record.id.clone(),
            user_id: "user_guest".into(),
            permissions: scope_domain::repository::collaboration::RepositoryMemberPermissions {
                can_push: true,
                ..scope_domain::repository::collaboration::RepositoryMemberPermissions::read_only(
                    ViewId::parse("private").unwrap(),
                )
            },
            created_at_unix: 1,
            updated_at_unix: 1,
        });
    store
        .repositories()
        .replace_repository_for_tests(repo)
        .await
        .unwrap();
    requests.open_request_from_ask(command()).await.unwrap();
    let settle = async |now_unix| {
        let ask = requests.request_by_id("req_ask").await.unwrap().unwrap();
        requests
            .apply_request_attention(crate::db::ApplyRequestAttentionCommand {
                repo_id: ask.repo_id.clone(),
                request_id: ask.id.clone(),
                actor_user_id: "user_owner".into(),
                expected_activity_version: ask.activity_version,
                action: scope_domain::requests::RequestAttentionAction::Settle,
                now_unix,
            })
            .await
            .unwrap();
        assert_eq!(
            queued_ids(&store, RequestQueueSection::SetAside).await,
            ["req_ask"]
        );
    };
    settle(6).await;
    let tx = requests
        .begin_request("req_ask", "user_guest")
        .await
        .unwrap();
    let taken = start_request_work(
        tx.request().clone(),
        tx.actor(),
        false,
        RequestWorkInput {
            request_id: "req_ask".to_string(),
            actor_user_id: "user_guest".to_string(),
            event_id: "event_work".to_string(),
            now_unix: 7,
        },
    )
    .unwrap();
    tx.save_work_change(&taken).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        queued_ids(&store, RequestQueueSection::Active).await,
        ["req_ask"]
    );

    settle(8).await;
    store
        .admin()
        .execute_for_tests(
            "UPDATE scope_requests
                SET name = 'login-timeout', head_oid = 'base', main_ancestor_oid = 'base',
                    review_base_oid = 'base', base_kind = 'Main', base_version = 1,
                    stack_status = 'main', stack_depth = 1, pushed_at_unix = 8
              WHERE id = 'req_ask'",
        )
        .await
        .unwrap();
    crate::db::test_support::request_fixtures::submitted(
        &requests,
        scope_domain::requests::SubmitRequestInput {
            request_id: "req_ask".into(),
            actor_user_id: "user_guest".into(),
            event_id: "event_submit".into(),
            now_unix: 9,
        },
    )
    .await;
    assert_eq!(
        queued_ids(&store, RequestQueueSection::Active).await,
        ["req_ask"]
    );
}
