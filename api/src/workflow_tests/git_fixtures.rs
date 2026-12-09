use super::*;

pub(super) fn git_test_repo(owner_id: &str) -> Repository {
    repo_with_backend(owner_id, VcsBackend::Git)
}

pub(super) fn git_test_state_with_repo() -> AppState {
    state_with_repo(git_test_repo(&test_owner_id()))
}

pub(super) async fn git_test_state_with_readme() -> AppState {
    let state = git_test_state_with_repo();
    replace_test_repo(&state, git_repo_with_readme(&state)).await;
    state
}

pub(super) async fn test_state_with_git_push_token(secret: &str) -> AppState {
    let state = git_test_state_with_repo();
    let mut repo = git_repo_with_readme(&state);
    repo.git_push_token = Some(GitPushToken {
        token_hash: token_hash(secret),
        owner_user_id: repo.record.owner_user_id.clone(),
        created_at_unix: unix_now(),
    });
    replace_test_repo(&state, repo).await;
    state
}

pub(super) async fn test_state_with_first_push_token() -> (AppState, String) {
    let state = git_test_state_with_repo();
    let (secret, token) = generate_first_push_token(&test_owner_id()).unwrap();
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, |repo| {
            repo.record.lifecycle_state = RepoLifecycleState::AwaitingFirstPush;
            repo.first_push_token = Some(token);
        })
        .await
        .unwrap();
    (state, secret)
}

pub(super) struct TempGitRepo(pub(super) PathBuf);

impl Deref for TempGitRepo {
    type Target = FsPath;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AsRef<FsPath> for TempGitRepo {
    fn as_ref(&self) -> &FsPath {
        &self.0
    }
}

impl Drop for TempGitRepo {
    fn drop(&mut self) {
        crate::git::storage::discard_dir(&self.0);
    }
}

pub(super) fn temp_git_repo(label: &str) -> TempGitRepo {
    let repo = unique_test_path(label);
    crate::git::storage::remove_dir_if_exists(&repo).unwrap();
    fs::create_dir_all(&repo).unwrap();
    run_git(
        None,
        &["init", "-b", "main", repo.to_str().unwrap()],
        "init test repo",
    )
    .unwrap();
    TempGitRepo(repo)
}

pub(super) fn unique_test_path(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "scope-vcs-{label}-{}-{}",
        std::process::id(),
        unix_now()
    ))
}

pub(super) fn clone_test_repo(source: &FsPath, label: &str, bare: bool) -> TempGitRepo {
    let repo = unique_test_path(label);
    crate::git::storage::remove_dir_if_exists(&repo).unwrap();
    let mut args = vec!["clone"];
    if bare {
        args.push("--bare");
    }
    args.extend([source.to_str().unwrap(), repo.to_str().unwrap()]);
    run_git(None, &args, "clone test repo").unwrap();
    TempGitRepo(repo)
}

pub(super) fn commit_all(repo: &FsPath, message: &str) {
    run_git(
        Some(repo),
        &[
            "-c",
            "user.name=Scope Test",
            "-c",
            "user.email=scope-test@example.test",
            "commit",
            "-m",
            message,
        ],
        "commit test repo",
    )
    .unwrap();
}

pub(super) fn commit_file(repo: &FsPath, path: &str, content: &str) {
    fs::write(repo.join(path), content).unwrap();
    run_git(Some(repo), &["add", path], "stage test file").unwrap();
    commit_all(repo, path);
}

pub(super) fn configure_bearer_header(repo: &FsPath, remote: &str, bearer: &str) {
    run_git(
        Some(repo),
        &[
            "config",
            "--replace-all",
            &format!("http.{remote}.extraHeader"),
            &format!("Authorization: {bearer}"),
            "^Authorization: ",
        ],
        "configure bearer header",
    )
    .unwrap();
}

pub(super) fn clone_with_bearer(
    remote: &str,
    destination: &FsPath,
    bearer_header_value: &str,
    action: &str,
) {
    let header = format!("http.{remote}.extraHeader=Authorization: {bearer_header_value}");
    run_git(
        None,
        &[
            "-c",
            &header,
            "clone",
            remote,
            destination.to_str().unwrap(),
        ],
        action,
    )
    .unwrap();
}

pub(super) const TEST_PUSH_HEAD_OID: &str = "1111111111111111111111111111111111111111";

pub(super) async fn insert_push_intent_header(
    state: &AppState,
    headers: &mut HeaderMap,
    user_id: &str,
    head_oid: &str,
) {
    let token = create_test_push_intent(state, user_id, head_oid).await;
    headers.insert("x-scope-push-intent", token.parse().unwrap());
}

pub(super) async fn configure_push_intent_header(
    state: &AppState,
    repo: &FsPath,
    remote: &str,
    user_id: &str,
) {
    let head_oid = git_head_oid(repo);
    let token = create_test_push_intent(state, user_id, &head_oid).await;
    let key = format!("http.{remote}.extraHeader");
    run_git(
        Some(repo),
        &[
            "config",
            "--add",
            key.as_str(),
            &format!("X-Scope-Push-Intent: {token}"),
        ],
        "configure push intent header",
    )
    .unwrap();
}

pub(super) async fn create_test_push_intent(
    state: &AppState,
    user_id: &str,
    head_oid: &str,
) -> String {
    let repo = find_repo(state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap();
    let config = repo.repo_config.clone();
    state
        .create_push_intent(
            TEST_REPO_ID,
            user_id,
            head_oid,
            PushIntentTarget::Canonical {
                base_config_hash: repo_config_fingerprint(&config).unwrap(),
                config: Box::new(config),
                base_git_frontier: repo.git_head.as_ref().map(|head| head.frontier()),
            },
        )
        .unwrap()
        .token
}

pub(super) fn git_push_token_headers(secret: &str) -> HeaderMap {
    authorization_headers(format!(
        "Basic {}",
        BASE64.encode(format!("scope:{secret}"))
    ))
}

pub(super) async fn live_file_content(state: &AppState, path: &str) -> Option<String> {
    let repo = find_repo(state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap();
    match repo.live_files.get(&ScopePath::parse(path).unwrap()) {
        Some(blob) => Some(blob_content(state, blob, &repo).await),
        None => None,
    }
}

pub(super) async fn persist_test_update(
    state: &AppState,
    update: impl Into<TestReceivePackUpdate>,
) -> Result<scope_domain::repository::git::GitHead, crate::error::ApiError> {
    persist_and_promote_test_update(state, update, &test_owner_id()).await
}

pub(super) fn test_git_segment_ref(label: &str) -> scope_domain::repository::git::GitSegmentRef {
    use sha2::{Digest, Sha256};

    scope_domain::repository::git::GitSegmentRef {
        segment_id: format!("test-{}", hex::encode(Sha256::digest(label.as_bytes()))),
        sha256: hex::encode(Sha256::digest(format!("pack:{label}").as_bytes())),
        plaintext_bytes: label.len() as u64,
        encoding_version: scope_storage::ENCODING_VERSION,
    }
}

pub(super) async fn ready_test_git_segment(
    state: &AppState,
    label: &str,
) -> scope_domain::repository::git::GitSegmentRef {
    let reservation = state.git_segment_store.reserve(TEST_REPO_ID).unwrap();
    state
        .metadata
        .repositories()
        .begin_git_segment_upload(
            TEST_REPO_ID,
            &reservation.segment_id,
            &reservation.object_key,
            scope_storage::ENCODING_VERSION,
            crate::persistence::unix_now().unwrap(),
        )
        .await
        .unwrap();
    let staged = state
        .git_segment_store
        .ingest_reserved_blocking_reader(
            TEST_REPO_ID,
            reservation,
            std::io::Cursor::new(format!("test segment {label}").into_bytes()),
            u64::MAX,
            None,
        )
        .await
        .unwrap();
    state
        .metadata
        .repositories()
        .mark_git_segment_upload_ready(
            &staged.segment,
            staged.encrypted_bytes,
            crate::persistence::unix_now().unwrap(),
        )
        .await
        .unwrap();
    state.git_segment_store.delete_local(&staged).await.unwrap();
    staged.segment
}

pub(super) enum TestReceivePackUpdate {
    Prepared(Box<PreparedReceivePackUpdate>),
    Raw(Box<ReceivePackUpdate>),
}

impl From<PreparedReceivePackUpdate> for TestReceivePackUpdate {
    fn from(update: PreparedReceivePackUpdate) -> Self {
        Self::Prepared(Box::new(update))
    }
}

impl From<ReceivePackUpdate> for TestReceivePackUpdate {
    fn from(update: ReceivePackUpdate) -> Self {
        Self::Raw(Box::new(update))
    }
}

pub(super) async fn persist_and_promote_test_update(
    state: &AppState,
    update: impl Into<TestReceivePackUpdate>,
    actor_id: &str,
) -> Result<scope_domain::repository::git::GitHead, crate::error::ApiError> {
    let prepared = match update.into() {
        TestReceivePackUpdate::Prepared(prepared) => *prepared,
        TestReceivePackUpdate::Raw(update) => {
            let mut update = *update;
            let reservation = state.git_segment_store.reserve(TEST_REPO_ID).unwrap();
            state
                .metadata
                .repositories()
                .begin_git_segment_upload(
                    TEST_REPO_ID,
                    &reservation.segment_id,
                    &reservation.object_key,
                    scope_storage::ENCODING_VERSION,
                    crate::persistence::unix_now()?,
                )
                .await?;
            let staged_segment = state
                .git_segment_store
                .ingest_reserved_blocking_reader(
                    TEST_REPO_ID,
                    reservation,
                    std::io::Cursor::new(b"test Git pack segment".to_vec()),
                    u64::MAX,
                    None,
                )
                .await
                .map_err(|error| crate::error::ApiError::internal_message(error.to_string()))?;
            state
                .metadata
                .repositories()
                .mark_git_segment_upload_ready(
                    &staged_segment.segment,
                    staged_segment.encrypted_bytes,
                    crate::persistence::unix_now()?,
                )
                .await?;
            let _upload_heartbeat = crate::git::import::GitSegmentUploadHeartbeat::start(
                state,
                staged_segment.segment.segment_id.clone(),
            );
            let staged_pack = crate::git::pool_pack::StagedPoolPack {
                pack: scope_domain::repository::git::GitPoolPack {
                    id: staged_segment.segment.segment_id.clone(),
                    storage: scope_domain::repository::git::GitPoolPackStorage::Segment(
                        staged_segment.segment.clone(),
                    ),
                    ..update.main_pack.clone()
                },
                local: crate::git::pool_pack::LocalPoolPack::Segment(
                    crate::git::import::StagedGitPack {
                        staged_segment,
                        _upload_heartbeat,
                    },
                ),
            };
            update.main_pack = staged_pack.pack.clone();
            PreparedReceivePackUpdate {
                update,
                staged_pack,
            }
        }
    };
    let persisted = git_receive_use_case::main_push::persist_main_push(
        state,
        TEST_REPO_OWNER,
        TEST_REPO_NAME,
        prepared,
        actor_id,
        &test_repo_incarnation(),
        Vec::new(),
    )
    .await?;
    let head = persisted.head;
    let _retained = persisted
        .staged_pack
        .retain_local(state, &persisted.incarnation)
        .await;
    persisted.staged_pack.finish(state).await;
    Ok(head)
}

pub(super) async fn receive_pack_access(
    state: &AppState,
    headers: &HeaderMap,
    owner: &str,
    repo_name: &str,
) -> Result<ReceivePackAccess, crate::error::ApiError> {
    crate::git::receive_pack_access(
        state,
        headers,
        owner,
        repo_name,
        &ViewId::parse("private").unwrap(),
    )
    .await
}

pub(super) async fn published_staging_repo(state: &AppState) -> PathBuf {
    ensure_ready_receive_pack_staging_repo(state, &owner_push_context(state).await)
        .await
        .unwrap()
        .path
}

pub(super) async fn owner_push_context(state: &AppState) -> scope_postgres::db::GitPushState {
    state
        .metadata
        .repositories()
        .git_push_state(TEST_REPO_OWNER, TEST_REPO_NAME, &test_owner_id())
        .await
        .unwrap()
        .unwrap()
}

pub(super) fn test_repo_incarnation() -> scope_domain::repository::RepositoryIncarnation {
    scope_domain::repository::RepositoryIncarnation::new(TEST_REPO_ID, "repoi_workflow_test")
        .expect("test repository identity is valid")
}

pub(super) fn request_object_shelves(
    state: &AppState,
    incarnation: &scope_domain::repository::RepositoryIncarnation,
) -> Vec<PathBuf> {
    let prefix = request_object_shelf_prefix(incarnation);
    fs::read_dir(state.repository_engine.cache_root())
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
        .map(|entry| entry.path())
        .collect()
}

pub(super) fn git_head_oid(repo: &FsPath) -> String {
    git_stdout_text(repo, &["rev-parse", "HEAD"], "read git head")
        .unwrap()
        .trim()
        .to_string()
}

pub(super) async fn apply_first_push_from_staging_repo(
    state: &AppState,
    staging_repo: &FsPath,
    config: RepoConfig,
) {
    let update = reviewed_update_from_staging_repo(
        state,
        TEST_REPO_OWNER,
        TEST_REPO_NAME,
        staging_repo,
        &test_owner_id(),
        config,
        ReviewedUpdateMode::FirstPush,
    )
    .await
    .unwrap();
    persist_test_update(state, update).await.unwrap();
}

pub(super) fn git_repo_with_readme(state: &AppState) -> Repository {
    let mut repo = git_test_repo(&test_owner_id());
    let path = ScopePath::parse("/README.md").unwrap();
    let content = source_blob(state, "hello");
    repo.graph.commits.push(LogicalCommit {
        occurred_at_unix: None,
        id: "rv1".to_string(),
        origin: LogicalCommitOrigin::CanonicalPush {
            source_head_oid: "rv1".to_string(),
        },
        author_id: repo.record.owner_user_id.clone(),
        message: "initial".to_string(),
        changes: vec![FileChange {
            label: ZoneId::parse("public").unwrap(),
            path: path.clone(),
            old_content: None,
            new_content: Some(content.clone()),
        }],
    });
    repo.live_files.insert(path, content);
    repo
}

pub(super) fn receive_pack_update(
    state: &AppState,
    changes: Vec<(&str, Option<&str>)>,
) -> ReceivePackUpdate {
    let config = repo_config(ZoneId::parse("public").unwrap());
    let head_oid = "1111111111111111111111111111111111111111";
    ReceivePackUpdate {
        occurred_at_unix: None,
        branch: format!("refs/heads/{DEFAULT_GIT_BRANCH}"),
        head_oid: head_oid.to_string(),
        base_git_frontier: None,
        author_id: test_owner_id(),
        message: "owner push".to_string(),
        git_head: scope_domain::repository::git::GitHead::new(
            "1111111111111111111111111111111111111111".to_string(),
            1,
            1,
        ),
        main_pack: scope_domain::repository::git::GitPoolPack {
            id: "test-main-pack".to_string(),
            owner: scope_domain::repository::git::GitPoolPackOwner::Main {
                first_sequence: 1,
                last_sequence: 1,
            },
            head_oid: head_oid.to_string(),
            prerequisites: Vec::new(),
            storage: scope_domain::repository::git::GitPoolPackStorage::Segment(
                test_git_segment_ref("test staged Git segment"),
            ),
        },
        landing_file_mutation: scope_domain::landing_file::RepositoryLandingFileMutation::Unchanged,
        previous_config: None,
        base_config_hash: repo_config_fingerprint(&config).unwrap(),
        config,
        open_requests_by_view: Default::default(),
        changes: changes
            .into_iter()
            .map(|(path, content)| ReviewedContentChange {
                path: repo_scope_path(path).unwrap(),
                content: content.map(|content| source_blob(state, content)),
            })
            .collect(),
    }
}

pub(super) fn push_intent_request_json(head_oid: &str, config: RepoConfig) -> String {
    push_intent_request_json_with_base(
        head_oid,
        repo_config_fingerprint(&repo_config(ZoneId::parse("public").unwrap())).unwrap(),
        config,
    )
}

pub(super) fn push_intent_request_json_with_base(
    head_oid: &str,
    base_config_hash: String,
    config: RepoConfig,
) -> String {
    serde_json::json!({
        "head_oid": head_oid,
        "base_config_hash": base_config_hash,
        "config": config,
        "view": "private",
    })
    .to_string()
}
