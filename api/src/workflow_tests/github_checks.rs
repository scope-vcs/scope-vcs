use super::{
    fake_github::{
        FakeGitHub, GITHUB_FULL_NAME, GITHUB_REPOSITORY_ID, INSTALLATION_ID, InstallationState,
        WEBHOOK_SECRET, check_run, connect_test_repository, deliver_event, github_repository,
        queue_webhook, webhook,
    },
    native_vcs::{Native, native, owner, requests::revision, upload, upsert},
    *,
};
use crate::{
    background_work::StopSignal,
    use_cases::{github, request_checks::checks_view},
};
use scope_api_contract::routes::{
    repo_request_auto_merge, repo_request_checks, repo_request_merge,
};
use scope_domain::requests::{Request as ScopeRequest, RequestCheckEvaluation};
use std::sync::{Mutex, atomic::Ordering};

mod announcements;
mod approval;
mod carrier_pull_requests;
mod check_lists;
mod github_main_publication;
mod github_main_sync;
mod github_repository_import;
mod issue_imports;
mod merge_confirmation;
mod public;
mod results;
mod review_bot_gate;
mod review_imports;
mod run_pages;
pub(super) use run_pages::failed_run;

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

pub(super) async fn uninstall_github(state: &AppState, fake: &FakeGitHub) {
    let states = &fake.installation_states;
    let gone = InstallationState::Uninstalled;
    states.lock().unwrap().insert(INSTALLATION_ID, gone);
    let installation = serde_json::json!({ "id": INSTALLATION_ID });
    let body = serde_json::json!({ "action": "deleted", "installation": installation });
    let uninstalled = webhook(state, "installation", body, WEBHOOK_SECRET).await;
    assert_eq!(uninstalled.status(), StatusCode::NO_CONTENT);
}

pub(super) async fn checks(state: &AppState, request_id: &str, bearer: &str) -> serde_json::Value {
    state
        .get(
            repo_request_checks(TEST_REPO_OWNER, TEST_REPO_NAME, request_id),
            bearer,
        )
        .ok()
        .await
}

pub(super) async fn push_pass(state: &AppState, now_unix: u64) -> usize {
    state.check_refreshes.settled().await;
    let (_running, stop) = StopSignal::channel();
    let queue = github::pushes::Queue::default();
    github::pushes::push_due_github_branches(state, &queue, 0, &stop, || Ok(now_unix))
        .await
        .unwrap()
}

pub(super) async fn auto_merge_pass(state: &AppState, now_unix: u64) -> usize {
    crate::use_cases::request_auto_merge::reconcile_once(state, now_unix)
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

pub(super) async fn insert_reader(state: &AppState) {
    let identity = (READER_SUBJECT, "member", "member@example.com");
    let permissions = RepositoryMemberPermissions::read_only(view("private"));
    add_test_member(state, identity, permissions).await;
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
    let contributor_user = test_user(contributor_id, "public", "public@example.com");
    insert_test_user(&native.state, contributor_user).await;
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
        Self::adopt(native, fake, author, request_id).await
    }

    async fn adopt(
        native: Native,
        fake: Arc<FakeGitHub>,
        author: (&'static str, String),
        request_id: String,
    ) -> Self {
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

    pub(super) async fn stacked(&self, name: &str) -> Self {
        let requests = self.state.metadata.requests();
        let parent = requests.latest_request_revision(&self.request_id).await;
        let parent = parent.unwrap().unwrap();
        let base = serde_json::json!({
            "kind": "request", "request_id": self.request_id,
            "revision_id": parent.id, "head_oid": parent.new_head_oid,
        });
        let body = serde_json::json!({ "name": name, "view": self.author.0, "base": base });
        let request_id = self.native.start_with(&self.author.1, body).await;
        let (native, fake) = (self.native.clone(), self.fake.clone());
        Self::adopt(native, fake, self.author.clone(), request_id).await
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

    pub(super) async fn current_evaluation(&self) -> RequestCheckEvaluation {
        let repositories = self.state.metadata.repositories();
        let record = repositories.repository_record(TEST_REPO_ID).await;
        let stored = self.stored().await;
        let view = checks_view(&self.state, &record.unwrap().unwrap(), &stored).await;
        view.unwrap().evaluation.unwrap()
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

    pub(super) async fn auto_merge(&self) -> serde_json::Value {
        let route = repo_request_auto_merge(TEST_REPO_OWNER, TEST_REPO_NAME, &self.request_id);
        self.state.get(route, &bearer_header()).ok().await
    }

    pub(super) async fn enable_auto_merge(&self) -> serde_json::Value {
        let route = repo_request_auto_merge(TEST_REPO_OWNER, TEST_REPO_NAME, &self.request_id);
        let body = serde_json::json!({
            "expected_revision_id": self.auto_merge().await["revision_id"],
            "expected_head_oid": self.head(),
        });
        self.native
            .app
            .post(route, &bearer_header(), body)
            .ok()
            .await
    }

    pub(super) fn approve(&self, bearer: &str) -> Call {
        let route = scope_api_contract::routes::repo_request_checks_approve(
            TEST_REPO_OWNER,
            TEST_REPO_NAME,
            &self.request_id,
        );
        let body = serde_json::json!({ "expected_head_oid": self.head() });
        self.native.app.post(route, bearer, body)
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

pub(super) fn merge(state: &AppState, request_id: &str) -> Call {
    let route = repo_request_merge(TEST_REPO_OWNER, TEST_REPO_NAME, request_id);
    state.post(route, &bearer_header(), None)
}
