use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restricted_child_warns_about_inherited_workflows_and_needs_its_own_check_approval() {
    let parent = contributor_draft(&[REQUIRED_CHECK]).await;
    let (state, fake) = (&parent.state, &parent.fake);
    let public = contributor();
    let member = reader();
    let workflow_path = ".github/workflows/ci.yml";
    let parent_head = parent
        .revise_files(&[(&format!("/{workflow_path}"), b"on: push\n")])
        .await;
    parent.native.submit(&public, &parent.request_id).await;
    parent.settle().await;
    expect_json(approve(&parent).await, StatusCode::OK).await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    let parent_tested = parent.tested().await;
    let parent_revision = state
        .metadata
        .requests()
        .latest_request_revision(&parent.request_id)
        .await
        .unwrap()
        .unwrap();
    let native = &parent.native;
    let child_id = native
        .start_with(
            &public,
            serde_json::json!({
                "name": "workflow-child", "view": "public",
                "base": {
                    "kind": "request", "request_id": parent.request_id,
                    "revision_id": parent_revision.id, "head_oid": parent_head,
                },
            }),
        )
        .await;
    let child_head = native
        .revise_files(
            ("public", &public),
            &child_id,
            &[("/child.txt", b"child layer\n")],
        )
        .await
        .head_oid;
    native.submit(&public, &child_id).await;
    parent.settle().await;
    let layer = native.changes(&public, &child_id, "").await;
    assert_eq!(layer["comparison"]["base_oid"], parent_head);
    let paths = layer["comparison"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(paths, ["child.txt"]);
    let waiting = checks(state, &child_id, &member).await;
    assert_eq!(waiting["state"], "awaiting-approval");
    assert_eq!(waiting["changes_github_workflows"], true);
    assert_eq!(push_pass(state, unix_now()).await, 0);
    let child_branch = format!("scope/requests/{child_id}");
    assert_eq!(fake.branch_head(&child_branch), None);
    state
        .metadata
        .admin()
        .execute_for_tests(&format!(
            "UPDATE scope_request_check_evaluations SET changes_github_workflows = NULL WHERE request_id = '{child_id}'"
        ))
        .await
        .unwrap();
    assert_eq!(
        crate::use_cases::request_checks::reconcile_request_checks_once(
            state,
            &mut Default::default(),
        )
        .await
        .unwrap(),
        1
    );
    let evaluation = async || {
        state
            .metadata
            .requests()
            .request_check_evaluation(&child_id, &child_head)
            .await
            .unwrap()
            .unwrap()
    };
    assert_eq!(evaluation().await.changes_github_workflows, Some(true));
    expect_json(
        api_request(
            router(state.clone()),
            "POST",
            &repo_request_checks_approve(TEST_REPO_OWNER, TEST_REPO_NAME, &child_id),
            Some(&member),
            Some(&serde_json::json!({ "expected_head_oid": child_head }).to_string()),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    let evaluation = evaluation().await;
    let tested = &evaluation.tested_oid;
    assert_eq!(fake.branch_head(&child_branch).as_ref(), Some(tested));
    assert_eq!(file_at(fake, tested, workflow_path), "on: push\n");
    assert_eq!(file_at(fake, tested, "child.txt"), "child layer\n");
    assert_eq!(file_at(fake, tested, PRIVATE_FILE), private_content());
    assert!(evaluation.check_commit_base.is_some());
    let parents = git_stdout_text(
        &fake.repository_path(),
        &["show", "-s", "--format=%P", tested],
        "read child check parents",
    )
    .unwrap();
    assert!(!parents.split_whitespace().any(|oid| oid == parent_tested));
}
