use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_visible_edits_remain_reviewable_in_restricted_revision_lists() {
    for (view, path) in [("public", "README.md"), ("agent", "src/lib.rs")] {
        let (state, _head, _source) = git_views_fixture(&format!("cancelled-review-{view}")).await;
        let owner = bearer_header();
        let started = expect_json(
            api_request(
                router(state.clone()),
                "POST",
                "/v1/repos/owner/repo/requests",
                Some(&owner),
                Some(&serde_json::json!({ "name": "cancelled-edits", "view": view }).to_string()),
            )
            .await,
            StatusCode::OK,
        )
        .await;
        let request_id = started["request"]["id"].as_str().unwrap();
        let (origin, _server) = spawn_test_server(&state).await;
        let remote = format!("{origin}/git/{view}/{TEST_REPO_ID}");
        let checkout = TempGitRepo(unique_test_path(&format!("cancelled-review-{view}-clone")));
        clone_with_bearer(&remote, &checkout, &owner, "clone restricted request view");
        let original = fs::read_to_string(checkout.join(path)).unwrap();
        fs::write(checkout.join(path), "temporary visible change\n").unwrap();
        run_git(Some(&checkout), &["add", path], "stage visible edit").unwrap();
        commit_all(&checkout, "edit visible file");
        let edited = git_head_oid(&checkout);
        fs::write(checkout.join(path), original).unwrap();
        run_git(Some(&checkout), &["add", path], "stage visible restoration").unwrap();
        commit_all(&checkout, "restore visible file");
        let restored = git_head_oid(&checkout);
        run_git(
            Some(&checkout),
            &[
                "-c",
                &format!("http.{remote}.extraHeader=Authorization: {owner}"),
                "push",
                &remote,
                "HEAD:refs/heads/cancelled-edits",
            ],
            "push cancelled visible edits",
        )
        .unwrap();
        submit_request(router(state.clone()), request_id, &owner).await;
        let revision = state
            .metadata
            .requests()
            .latest_request_revision(request_id)
            .await
            .unwrap()
            .unwrap();
        let reader = (view == "agent").then(member_bearer);
        for (mode, commit) in [("request", None), ("push", None), ("commit", Some(&edited))] {
            let selected = commit.map_or(String::new(), |oid| format!("&commit={oid}"));
            let changes = expect_json(
                api_request(
                    router(state.clone()),
                    "GET",
                    &format!(
                        "/v1/repos/owner/repo/requests/{request_id}/changes?revision={}&comparison={mode}{selected}",
                        revision.id
                    ),
                    reader.as_deref(),
                    None,
                )
                .await,
                StatusCode::OK,
            )
            .await;
            let files = changes["comparison"]["files"].as_array().unwrap();
            assert_eq!(changes["comparison"]["inspection"], "Complete");
            if commit.is_some() {
                assert_eq!(files.len(), 1);
                assert_eq!(files[0]["path"], path);
            } else {
                assert!(files.is_empty());
            }
            let commits = changes["revisions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["id"] == revision.id)
                .unwrap()["commits"]
                .as_array()
                .unwrap();
            assert_eq!(commits.len(), 2, "{view} {mode}: {changes}");
            for (commit, expected_oid) in commits.iter().zip([&edited, &restored]) {
                assert_eq!(commit["oid"], expected_oid.as_str());
                assert_eq!(commit["files"].as_array().unwrap().len(), 1);
                assert_eq!(commit["files"][0]["path"], path);
            }
        }
    }
}

async fn revision_files(
    repo: &ViewRepo,
    request_id: &str,
    reader: Option<&str>,
    query: &str,
) -> serde_json::Value {
    let uri = format!("/v1/repos/owner/repo/requests/{request_id}/changes{query}");
    let (status, body) = repo.native.call("GET", &uri, reader, None).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    serde_json::from_slice(&body).unwrap()
}

fn paths(files: &serde_json::Value) -> Vec<&str> {
    files
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelled_visible_edits_remain_reviewable_across_restricted_native_revisions() {
    for (request_view, path, added) in [
        ("public", "docs/guide.md", "docs/added.md"),
        ("agent", "src/lib.rs", "src/added.rs"),
    ] {
        let repo = ViewRepo::agent().await;
        let owner = bearer_header();
        let request_id = repo
            .native
            .start_request_id(&owner, "cancelled-edits", request_view)
            .await;
        repo.clone_ok(request_view, Some(&owner), "work").await;
        let original = repo.read("work", path).unwrap();
        let refspec = "HEAD:refs/requests/cancelled-edits";
        let mut revisions = Vec::new();
        for files in [
            vec![(path, "temporary visible change\n")],
            vec![(path, original.as_str()), (added, "kept\n")],
        ] {
            repo.commit("work", &files, "visible edit").await;
            repo.push_ok("work", &owner, request_view, refspec).await;
            let url = repo.url(request_view);
            let fetch = ["fetch", "--quiet", &url, "refs/requests/cancelled-edits"];
            repo.ok("work", Some(&owner), &fetch).await;
            repo.ok("work", None, &["reset", "--quiet", "--hard", "FETCH_HEAD"])
                .await;
            let changes = repo.native.changes(&owner, &request_id, "").await;
            revisions.push(
                changes["comparison"]["revision_id"]
                    .as_str()
                    .unwrap()
                    .to_string(),
            );
        }
        repo.native.submit(&owner, &request_id).await;
        let reader = (request_view == "agent").then(member_bearer);
        let reader = reader.as_deref();
        let listed = revision_files(&repo, &request_id, reader, "").await;
        let listed = listed["revisions"].as_array().unwrap();
        assert_eq!(listed.len(), 2, "{request_view}: {listed:?}");
        for (revision_id, expected) in revisions.iter().zip([vec![path], vec![added]]) {
            let entry = listed
                .iter()
                .find(|entry| entry["id"] == revision_id.as_str())
                .unwrap();
            assert_eq!(entry["inspection"], "Complete", "{entry}");
            let commits = entry["commits"].as_array().unwrap();
            assert_eq!(commits.len(), 1, "{entry}");
            assert_eq!(paths(&commits[0]["files"]), expected, "{entry}");
        }
        for (revision_id, mode, expected) in [
            (&revisions[0], "request", vec![path]),
            (&revisions[1], "request", vec![added]),
            (&revisions[1], "push", {
                let mut both = vec![added, path];
                both.sort_unstable();
                both
            }),
        ] {
            let query = format!("?revision={revision_id}&comparison={mode}");
            let changes = revision_files(&repo, &request_id, reader, &query).await;
            assert_eq!(changes["comparison"]["inspection"], "Complete");
            let mut files = paths(&changes["comparison"]["files"]);
            files.sort_unstable();
            assert_eq!(files, expected, "{request_view} {mode}: {changes}");
        }
    }
}
