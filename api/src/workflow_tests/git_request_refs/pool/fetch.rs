use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cold_fetch_advertises_and_installs_only_active_request_heads() {
    let (state, main, _) =
        super::super::super::push_intent_completion::published_git_fixture("fetch-open-pool").await;
    let source = clone_test_repo(&main, "fetch-open-source", false);
    let (origin, _server) = spawn_test_server(&state).await;
    let remote = format!("{origin}/git/private/{TEST_REPO_ID}");
    configure_bearer_header(&source, &remote, &bearer_header());
    let mut heads = Vec::new();
    for (name, terminal) in [
        ("active", None),
        ("closed", Some(false)),
        ("merged", Some(true)),
    ] {
        let id = start_request(&state, name).await;
        run_git(
            Some(&source),
            &["checkout", "-B", name, "origin/main"],
            "create independent request",
        )
        .unwrap();
        push_change(
            &source,
            &remote,
            &format!("refs/heads/{name}"),
            "request.txt",
            name,
            name,
        )
        .unwrap();
        let head = git_head_oid(&source);
        state
            .metadata
            .requests()
            .mutate_request_for_tests(&id, |request| {
                request.lifecycle = scope_domain::requests::RequestLifecycle {
                    submitted_at_unix: Some(request.updated_at_unix),
                    ..request.lifecycle.clone()
                };
                match terminal {
                    Some(false) => {
                        request.lifecycle = scope_domain::requests::RequestLifecycle {
                            closed_at_unix: Some(request.updated_at_unix),
                            closed_by_user_id: Some(test_owner_id()),
                            ..request.lifecycle.clone()
                        };
                    }
                    Some(true) => {
                        request.lifecycle = scope_domain::requests::RequestLifecycle {
                            merged_at_unix: Some(request.updated_at_unix),
                            merged_by_user_id: Some(test_owner_id()),
                            merged_head_oid: Some(head.clone()),
                            merged_main_oid: Some(
                                request.change.as_ref().unwrap().main_ancestor_oid.clone(),
                            ),
                            ..request.lifecycle.clone()
                        };
                    }
                    None => {}
                }
            })
            .await
            .unwrap();
        heads.push(head);
    }
    let replica = state.replica_for_tests();
    let folder = fetch_folder_for(
        &replica,
        &authorization_headers(bearer_header()),
        &ViewId::parse("private").unwrap(),
        &GitFetchAsk::Advertisement,
    )
    .await;
    let refs = git_stdout_text(
        &folder,
        &["for-each-ref", "--format=%(refname)"],
        "fetch advertised refs",
    )
    .unwrap();
    assert_eq!(
        refs.lines().collect::<Vec<_>>(),
        ["refs/heads/active", "refs/heads/main"]
    );
    let counts = git_stdout_text(
        &folder,
        &["count-objects", "-v"],
        "fetch folder object copies",
    )
    .unwrap();
    assert!(counts.lines().any(|line| line == "count: 0"));
    assert!(counts.lines().any(|line| line == "in-pack: 0"));
    assert!(has_commit(&folder, &heads[0]));
    for head in &heads[1..] {
        assert!(!has_commit(&folder, head));
    }
    let shelf = object_repos(&replica, &test_owner_id()).await.shared;
    assert!(has_commit(&shelf, &heads[0]));
    for head in &heads[1..] {
        assert!(!has_commit(&shelf, head));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rewritten_request_advertised_on_one_replica_is_fetchable_on_another() {
    let (state, _main) = test_state_with_mergeable_request("fetch-between-legs").await;
    let (source, remote, _server, old_head) =
        request_checkout(&state, "fetch-between-legs-source").await;
    let author = bearer_header_for(PUBLIC_SUBJECT, PUBLIC_EMAIL);
    let path = format!("/git/public/{TEST_REPO_ID}");
    let advertisement = api_request(
        router(state.clone()),
        "GET",
        &format!("{path}/info/refs?service=git-upload-pack"),
        Some(&author),
        None,
    )
    .await;
    assert_eq!(advertisement.status(), StatusCode::OK);
    let bytes = to_bytes(advertisement.into_body(), usize::MAX)
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains(&format!("{old_head} {REQUEST_REF}")));
    run_git(
        Some(&source),
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "--amend",
            "-m",
            "rewrite advertised head",
        ],
        "rewrite request",
    )
    .unwrap();
    let new_head = git_head_oid(&source);
    assert_ne!(old_head, new_head);
    run_git(
        Some(&source),
        &[
            "push",
            &format!("--force-with-lease={REQUEST_REF}:{old_head}"),
            &remote,
            &format!("HEAD:{REQUEST_REF}"),
        ],
        "replace advertised head",
    )
    .unwrap();
    let replica = state.replica_for_tests();
    let want = format!("want {old_head}");
    let payload = format!("{:04x}{want}00000009done\n", want.len() + 4);
    let response = router(replica.clone())
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri(format!("{path}/git-upload-pack"))
                .header(AUTHORIZATION, &author)
                .header(CONTENT_TYPE, "application/x-git-upload-pack-request")
                .body(Body::from(payload.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert!(
        bytes.windows(4).any(|bytes| bytes == b"PACK"),
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    insert_public_contributor(&state).await;
    let denied = router(replica)
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri(format!("{path}/git-upload-pack"))
                .header(
                    AUTHORIZATION,
                    bearer_header_for(CONTRIBUTOR_SUBJECT, CONTRIBUTOR_EMAIL),
                )
                .body(Body::from(payload))
                .unwrap(),
        )
        .await
        .unwrap();
    let denied = to_bytes(denied.into_body(), usize::MAX).await.unwrap();
    assert!(!denied.windows(4).any(|bytes| bytes == b"PACK"));
    assert!(String::from_utf8_lossy(&denied).contains("outside the visible refs"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unpushed_child_of_a_closed_parent_keeps_its_ref_without_the_parents() {
    let (state, main, _) =
        super::super::super::push_intent_completion::published_git_fixture("fetch-closed-parent")
            .await;
    let source = clone_test_repo(&main, "fetch-closed-parent-source", false);
    let (origin, _server) = spawn_test_server(&state).await;
    let remote = format!("{origin}/git/private/{TEST_REPO_ID}");
    configure_bearer_header(&source, &remote, &bearer_header());
    let parent_id = start_request(&state, "closed-parent").await;
    run_git(
        Some(&source),
        &["checkout", "-B", "closed-parent", "origin/main"],
        "create parent request",
    )
    .unwrap();
    push_change(
        &source,
        &remote,
        "refs/heads/closed-parent",
        "request.txt",
        "parent",
        "parent",
    )
    .unwrap();
    let head = git_head_oid(&source);
    let requests = state.metadata.requests();
    requests
        .mutate_request_for_tests(&parent_id, |request| {
            request.lifecycle = scope_domain::requests::RequestLifecycle {
                submitted_at_unix: Some(request.updated_at_unix),
                ..request.lifecycle.clone()
            };
        })
        .await
        .unwrap();
    let parent = requests
        .request_for_tests(&parent_id)
        .await
        .unwrap()
        .unwrap();
    let revision = requests
        .request_revision_with_head(&parent_id, &head)
        .await
        .unwrap()
        .unwrap();
    let child = api_request(
        router(state.clone()),
        "POST",
        &format!("/v1/repos/{TEST_REPO_ID}/requests"),
        Some(&bearer_header()),
        Some(
            &serde_json::json!({
                "name": "open-child",
                "view": "private",
                "base": {
                    "kind": "request",
                    "request_id": parent.id,
                    "revision_id": revision.id,
                    "head_oid": head,
                },
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(child.status(), StatusCode::OK);
    let child = response_json(child).await["request"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let child = requests.request_for_tests(&child).await.unwrap().unwrap();
    let reader = scope_postgres::db::GitFetchReader {
        repo_id: &parent.repo_id,
        visibility_fingerprint: "shared-head",
        view: &ViewId::parse("private").unwrap(),
        user_id: None,
    };
    let repositories = state.metadata.repositories();
    let now = unix_now();
    repositories
        .record_git_fetch_advertisement(&reader, "main", std::slice::from_ref(&parent), now)
        .await
        .unwrap();
    repositories
        .record_git_fetch_advertisement(&reader, "main", &[child], now)
        .await
        .unwrap();
    repositories
        .record_git_fetch_advertisement(&reader, "main", std::slice::from_ref(&parent), now)
        .await
        .unwrap();
    let advertised = repositories
        .advertised_git_fetch_heads(&reader, std::slice::from_ref(&head), now)
        .await
        .unwrap();
    let scope_domain::requests::GitFetchHead::Requests(requests) = &advertised[0].1 else {
        panic!("request head was saved as main")
    };
    assert_eq!(requests.len(), 2);
    let closed = api_request(
        router(state.clone()),
        "DELETE",
        &format!("/v1/repos/{TEST_REPO_ID}/requests/{parent_id}"),
        Some(&bearer_header()),
        None,
    )
    .await;
    assert_eq!(closed.status(), StatusCode::OK);
    let replica = state.replica_for_tests();
    let folder = fetch_folder_for(
        &replica,
        &authorization_headers(bearer_header()),
        &ViewId::parse("private").unwrap(),
        &GitFetchAsk::Advertisement,
    )
    .await;
    let refs = git_stdout_text(
        &folder,
        &["for-each-ref", "--format=%(refname)"],
        "fetch advertised refs",
    )
    .unwrap();
    assert_eq!(
        refs.lines().collect::<Vec<_>>(),
        ["refs/heads/main", "refs/heads/open-child"]
    );
    assert!(has_commit(&folder, &head));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cached_copy_whose_head_names_an_unborn_branch_still_advertises_main() {
    let (state, _main, head) =
        super::super::super::push_intent_completion::published_git_fixture("fetch-unborn-head")
            .await;
    let headers = authorization_headers(bearer_header());
    drop(fetch_folder(&state, &headers, &ViewId::parse("private").unwrap()).await);
    let canonical = state
        .repository_engine
        .repository_path(&test_repo_incarnation());
    run_git(
        Some(&canonical),
        &["symbolic-ref", "HEAD", "refs/heads/master"],
        "leave the cached head on an unborn branch",
    )
    .unwrap();

    let folder = fetch_folder(&state, &headers, &ViewId::parse("private").unwrap()).await;

    assert_eq!(ref_head(&folder, "refs/heads/main"), head);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_prepares_no_pushed_request_and_a_transfer_only_the_wanted_one() {
    let (state, main, _) =
        super::super::super::push_intent_completion::published_git_fixture("fetch-asked-only")
            .await;
    let source = clone_test_repo(&main, "fetch-asked-only-source", false);
    let (origin, _server) = spawn_test_server(&state).await;
    let remote = format!("{origin}/git/private/{TEST_REPO_ID}");
    configure_bearer_header(&source, &remote, &bearer_header());
    let mut heads = Vec::new();
    for (name, start) in [
        ("sibling", "origin/main"),
        ("built-on-sibling", "sibling"),
        ("unrelated", "origin/main"),
    ] {
        start_request(&state, name).await;
        run_git(
            Some(&source),
            &["checkout", "-B", name, start],
            "create request branch",
        )
        .unwrap();
        push_change(
            &source,
            &remote,
            &format!("refs/heads/{name}"),
            &format!("{name}.txt"),
            name,
            name,
        )
        .unwrap();
        heads.push(git_head_oid(&source));
    }
    let replica = state.replica_for_tests();
    let headers = authorization_headers(bearer_header());
    let prepared_refs = |ask: GitFetchAsk| {
        let replica = replica.clone();
        let headers = headers.clone();
        async move {
            let folder =
                fetch_folder_for(&replica, &headers, &ViewId::parse("private").unwrap(), &ask)
                    .await;
            let refs = git_stdout_text(
                &folder,
                &["for-each-ref", "--format=%(refname)", "refs/heads"],
                "prepared fetch refs",
            )
            .unwrap();
            (folder, refs.lines().map(str::to_string).collect::<Vec<_>>())
        }
    };

    let (folder, refs) = prepared_refs(GitFetchAsk::Listing {
        named_refs: ["refs/heads/built-on-sibling".to_string()].into(),
    })
    .await;
    assert_eq!(refs, ["refs/heads/main"]);
    assert!(heads.iter().all(|head| !has_commit(&folder, head)));
    let (folder, refs) = prepared_refs(GitFetchAsk::Transfer {
        wants: vec![heads[1].clone()],
        shallow: false,
    })
    .await;
    assert_eq!(refs, ["refs/heads/built-on-sibling", "refs/heads/main"]);
    assert!(has_commit(&folder, &heads[0]));
    assert!(has_commit(&folder, &heads[1]));
    assert!(!has_commit(&folder, &heads[2]));

    let (replica_origin, _replica_server) = spawn_test_server(&replica).await;
    let replica_remote = format!("{replica_origin}/git/private/{TEST_REPO_ID}");
    let reader = TempGitRepo(unique_test_path("fetch-asked-only-reader"));
    run_git(None, &["init", reader.to_str().unwrap()], "init reader").unwrap();
    configure_bearer_header(&reader, &replica_remote, &bearer_header());
    run_git(
        Some(&reader),
        &[
            "-c",
            "protocol.version=2",
            "fetch",
            &replica_remote,
            "built-on-sibling",
        ],
        "fetch one request by name",
    )
    .unwrap();
    assert_eq!(ref_head(&reader, "FETCH_HEAD"), heads[1]);
    assert!(has_commit(&reader, &heads[0]));
    let (folder, _) = prepared_refs(GitFetchAsk::Transfer {
        wants: vec![heads[1].clone()],
        shallow: false,
    })
    .await;
    assert!(!has_commit(&folder, &heads[2]));

    let (_, refs) = prepared_refs(GitFetchAsk::Advertisement).await;
    assert_eq!(
        refs,
        [
            "refs/heads/built-on-sibling",
            "refs/heads/main",
            "refs/heads/sibling",
            "refs/heads/unrelated"
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plain_fetch_from_a_cold_replica_lists_every_pushed_request_and_prune_keeps_them() {
    let (state, main, _) =
        super::super::super::push_intent_completion::published_git_fixture("fetch-unprepared")
            .await;
    let source = clone_test_repo(&main, "fetch-unprepared-source", false);
    let (origin, _server) = spawn_test_server(&state).await;
    let remote = format!("{origin}/git/private/{TEST_REPO_ID}");
    configure_bearer_header(&source, &remote, &bearer_header());
    let names = ["agent-a", "agent-b", "agent-c"];
    let mut heads = std::collections::BTreeMap::new();
    let mut ids = Vec::new();
    for name in names {
        ids.push(start_request(&state, name).await);
        run_git(
            Some(&source),
            &["checkout", "-B", name, "origin/main"],
            "create agent branch",
        )
        .unwrap();
        push_change(
            &source,
            &remote,
            &format!("refs/heads/{name}"),
            &format!("{name}.txt"),
            name,
            name,
        )
        .unwrap();
        heads.insert(name.to_string(), git_head_oid(&source));
    }

    let pooled = state
        .metadata
        .repositories()
        .git_pooled_request_heads(
            TEST_REPO_ID,
            &[
                (ids[0].clone(), heads["agent-a"].clone()),
                (ids[1].clone(), heads["agent-a"].clone()),
            ],
        )
        .await
        .unwrap();
    assert_eq!(pooled, [ids[0].clone()].into());

    let replica = state.replica_for_tests();
    let (replica_origin, _replica_server) = spawn_test_server(&replica).await;
    let replica_remote = format!("{replica_origin}/git/private/{TEST_REPO_ID}");
    let reader = TempGitRepo(unique_test_path("fetch-unprepared-reader"));
    run_git(None, &["init", reader.to_str().unwrap()], "init reader").unwrap();
    configure_bearer_header(&reader, &replica_remote, &bearer_header());
    run_git(
        Some(&reader),
        &["remote", "add", "origin", &replica_remote],
        "add origin",
    )
    .unwrap();
    let tracked = |reader: &FsPath| {
        git_stdout_text(
            reader,
            &[
                "for-each-ref",
                "--format=%(refname:lstrip=3) %(objectname)",
                "refs/remotes/origin/agent-*",
            ],
            "tracked agent refs",
        )
        .unwrap()
        .lines()
        .map(|line| {
            let (name, oid) = line.split_once(' ').unwrap();
            (name.to_string(), oid.to_string())
        })
        .collect::<std::collections::BTreeMap<_, _>>()
    };
    let fetch = ["-c", "protocol.version=2", "fetch", "--prune", "origin"];
    run_git(Some(&reader), &fetch, "plain fetch from the cold replica").unwrap();
    assert_eq!(tracked(&reader), heads);
    assert!(heads.values().all(|head| has_commit(&reader, head)));

    run_git(
        Some(&source),
        &["checkout", "-B", "agent-b", "origin/main"],
        "return to agent-b",
    )
    .unwrap();
    run_git(
        Some(&source),
        &["reset", "--hard", &heads["agent-b"]],
        "start from agent-b's head",
    )
    .unwrap();
    push_change(
        &source,
        &remote,
        "refs/heads/agent-b",
        "agent-b.txt",
        "agent-b again",
        "agent-b again",
    )
    .unwrap();
    heads.insert("agent-b".to_string(), git_head_oid(&source));
    run_git(Some(&reader), &fetch, "prune fetch from the cold replica").unwrap();
    assert_eq!(tracked(&reader), heads);
    assert!(has_commit(&reader, &heads["agent-b"]));
}
