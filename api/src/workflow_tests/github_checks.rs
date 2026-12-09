use super::{
    fake_github::{
        FakeGitHub, GITHUB_FULL_NAME, GITHUB_REPOSITORY_ID, INSTALLATION_ID, WEBHOOK_SECRET,
        check_run, connect_test_repository, deliver_event, github_repository, webhook,
    },
    native_vcs::{Native, native, owner, requests::revision, upload, upsert},
    *,
};
use crate::use_cases::github;
use scope_api_contract::routes::{repo_request_checks, repo_request_merge};
use scope_domain::requests::{Request as ScopeRequest, RequestCheckEvaluation};
use std::sync::{Mutex, atomic::Ordering};

mod carrier_pull_requests;
mod checks;
mod delivery_queue;
mod github_connection_and_runs;
mod github_main_publication;
mod public;
mod public_repositories;
mod push_failures;
mod results;
mod review_bot_gate;
mod review_imports;
mod run_page;

pub(super) const REQUIRED_CHECK: &str = "ci / test";
pub(super) const REQUEST_FILE: &str = "/request.txt";

pub(super) async fn connect_github(state: &mut AppState, required: &[&str]) -> Arc<FakeGitHub> {
    let fake = FakeGitHub::install(state).await;
    connect_test_repository(state, GITHUB_REPOSITORY_ID, GITHUB_FULL_NAME, 0).await;
    let repositories = state.metadata.repositories();
    repositories
        .set_github_required_checks(
            TEST_REPO_ID,
            &test_owner_id(),
            required.iter().map(|name| name.to_string()).collect(),
        )
        .await
        .unwrap();
    fake
}

pub(super) async fn checks(state: &AppState, request_id: &str, bearer: &str) -> serde_json::Value {
    expect_json(
        api_request(
            router(state.clone()),
            "GET",
            &repo_request_checks(TEST_REPO_OWNER, TEST_REPO_NAME, request_id),
            Some(bearer),
            None,
        )
        .await,
        StatusCode::OK,
    )
    .await
}

pub(super) async fn push_pass(state: &AppState, now_unix: u64) -> usize {
    state.check_refreshes.settled().await;
    github::pushes::push_due_github_branches(state, now_unix)
        .await
        .unwrap()
}

pub(super) async fn connected_native(required: &[&str]) -> (Native, Arc<FakeGitHub>) {
    let mut native = native().await;
    let fake = connect_github(&mut native.state, required).await;
    native.app = router(native.state.clone());
    native.seed_main().await;
    (native, fake)
}

pub(super) struct OwnerRequest {
    pub(super) native: Native,
    pub(super) state: AppState,
    pub(super) fake: Arc<FakeGitHub>,
    pub(super) request_id: String,
    author: (&'static str, String),
    head: Mutex<String>,
}

pub(super) async fn owner_request(required: &[&str]) -> OwnerRequest {
    let (native, fake) = connected_native(required).await;
    let request = OwnerRequest::start(native, fake, ("private", owner()), "checks").await;
    request.revise("request work\n").await;
    request.native.submit(&owner(), &request.request_id).await;
    request.settle().await;
    request
}

pub(super) const CONTRIBUTOR_SUBJECT: &str = "user_public";
pub(super) const READER_SUBJECT: &str = "user_member";

pub(super) fn contributor() -> String {
    bearer_header_for(CONTRIBUTOR_SUBJECT, "public@example.com")
}

pub(super) fn reader() -> String {
    bearer_header_for(READER_SUBJECT, "member@example.com")
}

pub(super) fn reader_id() -> String {
    scope_postgres::db::scope_user_id_for_auth_identity("clerk", READER_SUBJECT)
}

pub(super) async fn insert_reader(state: &AppState) {
    let auth = state.metadata.auth();
    auth.insert_user_for_tests(test_user(reader_id(), "member", "member@example.com"))
        .await
        .unwrap();
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, |repo| {
            repo.collaboration.members.push(test_repository_member(
                TEST_REPO_ID,
                reader_id(),
                RepositoryMemberPermissions::read_only(ViewId::parse("private").unwrap()),
            ));
        })
        .await
        .unwrap();
}

pub(super) async fn contributor_request(required: &[&str]) -> OwnerRequest {
    let request = contributor_draft(required).await;
    request
        .native
        .submit(&contributor(), &request.request_id)
        .await;
    request.settle().await;
    request
}

pub(super) async fn contributor_draft(required: &[&str]) -> OwnerRequest {
    let (native, fake) = connected_native(required).await;
    let contributor_id =
        scope_postgres::db::scope_user_id_for_auth_identity("clerk", CONTRIBUTOR_SUBJECT);
    let auth = native.state.metadata.auth();
    auth.insert_user_for_tests(test_user(contributor_id, "public", "public@example.com"))
        .await
        .unwrap();
    insert_reader(&native.state).await;
    let request =
        OwnerRequest::start(native, fake, ("public", contributor()), "contribution").await;
    request.revise("contribution\n").await;
    request
}

impl OwnerRequest {
    pub(super) async fn start(
        native: Native,
        fake: Arc<FakeGitHub>,
        author: (&'static str, String),
        name: &str,
    ) -> Self {
        let request_id = native.start_request_id(&author.1, name, author.0).await;
        let head = stored_request(&native.state, &request_id)
            .await
            .change()
            .unwrap()
            .head_oid
            .clone();
        OwnerRequest {
            state: native.state.clone(),
            native,
            fake,
            request_id,
            author,
            head: Mutex::new(head),
        }
    }

    pub(super) fn head(&self) -> String {
        self.head.lock().unwrap().clone()
    }

    pub(super) fn branch(&self) -> String {
        format!("scope/requests/{}", self.request_id)
    }

    pub(super) async fn settle(&self) {
        self.state.check_refreshes.settled().await;
    }

    pub(super) async fn revise_files(&self, files: &[(&str, &[u8])]) -> String {
        self.revise_on(BTreeMap::new(), files).await
    }

    pub(super) async fn revise_on(
        &self,
        base_zone_seqs: BTreeMap<ZoneId, u64>,
        files: &[(&str, &[u8])],
    ) -> String {
        let ops = files
            .iter()
            .map(|(path, bytes)| upsert(path, bytes))
            .collect();
        let uploads = files.iter().map(|(_, bytes)| upload(bytes)).collect();
        let body = scope_vcs::NativeRequestRevisionRequest {
            base_zone_seqs,
            ..revision(ops, uploads)
        };
        let (view, bearer) = (self.author.0, &self.author.1);
        let revised = self
            .native
            .revise(view, bearer, &self.request_id, &body)
            .await;
        *self.head.lock().unwrap() = revised.head_oid.clone();
        self.settle().await;
        revised.head_oid
    }

    pub(super) async fn revise(&self, contents: &str) -> String {
        self.revise_files(&[(REQUEST_FILE, contents.as_bytes())])
            .await
    }

    pub(super) async fn evaluation(&self) -> RequestCheckEvaluation {
        self.settle().await;
        self.state
            .metadata
            .requests()
            .request_check_evaluation(&self.request_id, &self.head())
            .await
            .unwrap()
            .unwrap()
    }

    pub(super) async fn tested(&self) -> String {
        self.evaluation().await.tested_oid
    }

    pub(super) async fn stored(&self) -> ScopeRequest {
        stored_request(&self.state, &self.request_id).await
    }

    pub(super) async fn checks(&self) -> serde_json::Value {
        checks(&self.state, &self.request_id, &owner()).await
    }

    pub(super) async fn report(&self, runs: &[(u64, &str, Option<&str>)]) -> String {
        let tested = self.tested().await;
        let runs = runs
            .iter()
            .map(|(id, name, conclusion)| check_run(*id, name, &tested, *conclusion))
            .collect();
        self.fake.report_check_runs(&tested, runs);
        tested
    }

    pub(super) async fn deliver(&self, runs: &[(u64, &str, Option<&str>)]) -> String {
        let tested = self.report(runs).await;
        deliver_check_run(&self.state, GITHUB_REPOSITORY_ID, &tested).await;
        tested
    }

    pub(super) async fn approve(&self, bearer: &str) -> Response {
        api_request(
            self.native.app.clone(),
            "POST",
            &scope_api_contract::routes::repo_request_checks_approve(
                TEST_REPO_OWNER,
                TEST_REPO_NAME,
                &self.request_id,
            ),
            Some(bearer),
            Some(&serde_json::json!({ "expected_head_oid": self.head() }).to_string()),
        )
        .await
    }

    pub(super) async fn merge(&self) -> Response {
        merge(&self.state, &self.request_id).await
    }
}

pub(super) fn github_file(fake: &FakeGitHub, revision: &str, path: &str) -> Option<String> {
    github_file_at(&fake.repository_path(), revision, path)
}

pub(super) fn github_file_at(repository: &FsPath, revision: &str, path: &str) -> Option<String> {
    let output = crate::git::command::run_git_output(
        Some(repository),
        &["show", &format!("{revision}:{path}")],
        "read fake GitHub file",
    )
    .unwrap();
    output
        .status
        .success()
        .then(|| String::from_utf8(output.stdout).unwrap())
}

pub(super) async fn native_main_oid(state: &AppState) -> String {
    let store = state.metadata.native_vcs();
    store
        .main_state(TEST_REPO_ID)
        .await
        .unwrap()
        .unwrap()
        .main_oid
}

pub(super) async fn stored_request(state: &AppState, request_id: &str) -> ScopeRequest {
    state
        .metadata
        .requests()
        .request_for_tests(request_id)
        .await
        .unwrap()
        .unwrap()
}

pub(super) async fn deliver_check_run(state: &AppState, repository_id: u64, commit_oid: &str) {
    deliver_event(
        state,
        "check_run",
        "completed",
        repository_id,
        serde_json::json!({ "id": 1, "head_sha": commit_oid }),
    )
    .await;
}

pub(super) async fn merge(state: &AppState, request_id: &str) -> Response {
    api_request(
        router(state.clone()),
        "POST",
        &repo_request_merge(TEST_REPO_OWNER, TEST_REPO_NAME, request_id),
        Some(&bearer_header()),
        None,
    )
    .await
}
