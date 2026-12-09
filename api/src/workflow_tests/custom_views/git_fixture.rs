use super::*;

pub(in crate::workflow_tests) async fn push_config(
    state: &AppState,
    head_oid: &str,
    config: &RepoConfig,
) -> Response {
    let base = repo_config_fingerprint(&stored_repo(state).await.repo_config).unwrap();
    api_request(
        router(state.clone()),
        "POST",
        "/v1/repos/owner/repo/push-intents",
        Some(&bearer_header()),
        Some(&push_intent_request_json_with_base(
            head_oid,
            base,
            config.clone(),
        )),
    )
    .await
}

async fn publish(state: &AppState, label: &str, config: RepoConfig) -> (String, TempGitRepo) {
    let source = temp_git_repo(label);
    for (path, content) in FILES {
        let path = source.join(path.trim_start_matches('/'));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    run_git(Some(&source), &["add", "-A"], "add custom view files").unwrap();
    commit_all(&source, "initial");
    let bare = clone_test_repo(&source, &format!("{label}-bare"), true);
    let head = git_head_oid(&bare);
    apply_first_push_from_staging_repo(state, &bare, config).await;
    (head, source)
}

pub(in crate::workflow_tests) async fn git_views_fixture(
    label: &str,
) -> (AppState, String, TempGitRepo) {
    let state = git_test_state_with_repo();
    cache_test_jwks(&state);
    let (head, source) = publish(&state, label, config_with(Vec::new(), &[])).await;
    add_member(&state).await;
    expect_json(
        push_config(&state, &head, &agent_config("Agent", &["public"])).await,
        StatusCode::OK,
    )
    .await;
    assign_member(&state, "agent", false).await;
    (state, head, source)
}

fn git_with_member(repo: Option<&FsPath>, remote: &str, args: &[&str], action: &str) -> String {
    let header = format!(
        "http.{remote}.extraHeader=Authorization: {}",
        member_bearer()
    );
    let mut command = vec!["-c", header.as_str()];
    command.extend_from_slice(args);
    let output = run_git_output(repo, &command, action).unwrap();
    assert!(
        output.status.success(),
        "{action}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

pub(in crate::workflow_tests) struct AgentCheckout {
    pub(in crate::workflow_tests) path: TempGitRepo,
    remote: String,
    _server: TestServer,
}

pub(in crate::workflow_tests) async fn agent_checkout(
    state: &AppState,
    label: &str,
) -> AgentCheckout {
    let (origin, server) = spawn_test_server(state).await;
    let remote = format!("{origin}/git/agent/{TEST_REPO_ID}");
    let path = TempGitRepo(unique_test_path(label));
    git_with_member(
        None,
        &remote,
        &["clone", &remote, path.to_str().unwrap()],
        "clone the agent view",
    );
    AgentCheckout {
        path,
        remote,
        _server: server,
    }
}

impl AgentCheckout {
    pub(in crate::workflow_tests) fn commit(
        &self,
        files: &[(&str, &str)],
        message: &str,
    ) -> String {
        for (path, content) in files {
            let path = self.path.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        run_git(Some(&self.path), &["add", "-A"], "stage agent change").unwrap();
        commit_all(&self.path, message);
        git_head_oid(&self.path)
    }

    pub(in crate::workflow_tests) fn push(
        &self,
        target_ref: &str,
        extra_headers: &[String],
    ) -> std::process::Output {
        let mut args = vec![
            "-c".to_string(),
            format!(
                "http.{}.extraHeader=Authorization: {}",
                self.remote,
                member_bearer()
            ),
        ];
        for header in extra_headers {
            args.push("-c".to_string());
            args.push(format!("http.{}.extraHeader={header}", self.remote));
        }
        args.extend([
            "push".to_string(),
            self.remote.clone(),
            format!("HEAD:{target_ref}"),
        ]);
        let args = args.iter().map(String::as_str).collect::<Vec<_>>();
        run_git_output(Some(&self.path), &args, "push through the agent view").unwrap()
    }

    pub(in crate::workflow_tests) fn fetch_main(&self) -> String {
        git_with_member(
            Some(&self.path),
            &self.remote,
            &["fetch", &self.remote, "refs/heads/main"],
            "fetch agent main",
        );
        git_stdout_text(&self.path, &["rev-parse", "FETCH_HEAD"], "read revision")
            .unwrap()
            .trim()
            .to_string()
    }
}

pub(in crate::workflow_tests) fn contains_commit(
    repo: &FsPath,
    ancestor: &str,
    descendant: &str,
) -> bool {
    run_git_output(
        Some(repo),
        &["merge-base", "--is-ancestor", ancestor, descendant],
        "check commit ancestry",
    )
    .unwrap()
    .status
    .success()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn git_config_pushes_rename_views_and_refuse_removals_and_the_view_limit() {
    let (state, head, _source) = git_views_fixture("custom-views-config-pushes").await;
    let sets_before = stored_repo(&state).await.visibility_change_sets;
    expect_json(
        push_config(&state, &head, &agent_config("Agents", &["public"])).await,
        StatusCode::OK,
    )
    .await;
    let renamed = stored_repo(&state).await;
    assert_eq!(renamed.visibility_change_sets, sets_before);
    assert_eq!(
        renamed.repo_config.views().display_name(&view("agent")),
        "Agents"
    );
    expect_json(
        push_config(&state, &head, &agent_and_ops_config()).await,
        StatusCode::OK,
    )
    .await;

    let without_agent = config_with(vec![custom_view("ops", "Ops", &[])], &[("/ops/**", "ops")]);
    let refused = expect_json(
        push_config(&state, &head, &without_agent).await,
        StatusCode::CONFLICT,
    )
    .await;
    assert!(
        refused
            .to_string()
            .contains("view Agent cannot be removed because members are still assigned to it"),
        "{refused}"
    );
    let refused = expect_json(
        push_config(&state, &head, &agent_config("Agent", &["public"])).await,
        StatusCode::CONFLICT,
    )
    .await;
    assert!(
        refused
            .to_string()
            .contains("zone ops cannot be removed because files are still labelled with it"),
        "{refused}"
    );
    assert_eq!(
        stored_repo(&state).await.repo_config,
        agent_and_ops_config()
    );

    let mut crowded = serde_json::to_value(agent_and_ops_config()).unwrap();
    let defined = crowded["views"].as_array().unwrap().len();
    for index in defined..=Views::MAX_VIEWS {
        crowded["views"].as_array_mut().unwrap().push(
            serde_json::to_value(view_reading(
                &format!("team{index}"),
                &format!("Team {index}"),
                &["public"],
            ))
            .unwrap(),
        );
    }
    assert_eq!(
        crowded["views"].as_array().unwrap().len(),
        Views::MAX_VIEWS + 1
    );
    let refused = api_request(
        router(state.clone()),
        "POST",
        "/v1/repos/owner/repo/push-intents",
        Some(&bearer_header()),
        Some(
            &serde_json::json!({
                "head_oid": head,
                "base_config_hash": repo_config_fingerprint(&agent_and_ops_config()).unwrap(),
                "config": crowded,
                "view": "private",
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        stored_repo(&state).await.repo_config,
        agent_and_ops_config()
    );
}
