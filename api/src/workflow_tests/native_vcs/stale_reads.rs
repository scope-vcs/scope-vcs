use super::*;
use crate::vcs::StoredJson;
use crate::{
    error::{ApiError, ErrorKind},
    git::upload::direct::RefListing,
    http::responses::HistoryFeed,
    use_cases::request_revision_list::{RequestDiffRange, RequestRevisionSelection},
    vcs::{
        BlobPacks, SlabReads, TipIndex,
        git_bridge::{self, GitRead, HistoryReach, NativeGitReader, RequestRefs},
        request_reads,
        web::{self, WebRepo},
    },
};
use axum::body::Bytes;
use scope_postgres::db::{
    CreateRepositoryCommand, NativeAnchorScope, NativeAnchorTarget, NativeGitAnchor,
    NativeRequestGitTip, NativeRequestTipScope, native_state_key, scope_user_id_for_auth_identity,
};
use scope_storage::{BackendError, MultipartUpload, ObjectBackend, RemoteReader, UploadedPart};

const NEW_SECRET: &str = "/secret/new-secret.txt";
const NEW_MESSAGE: &str = "rotate the launch codes";
pub(super) const SAME_RULES: &[(&str, &str)] = &[("/secret/**", "private")];

type Outcomes = Vec<(&'static str, Result<String, ErrorKind>)>;

fn json<T: Serialize>(read: Result<T, ApiError>) -> Result<String, ErrorKind> {
    read.map(|read| serde_json::to_string(&read).unwrap())
        .map_err(|error| error.kind)
}

fn stored(read: Result<StoredJson, ApiError>) -> Result<String, ErrorKind> {
    read.map(|read| String::from_utf8(read.bytes.to_vec()).unwrap())
        .map_err(|error| error.kind)
}

fn listed(read: &StoredJson) -> Vec<String> {
    requests::paths(&serde_json::from_slice(&read.bytes).unwrap())
}

fn assert_all_refused(outcomes: &Outcomes, kind: ErrorKind) {
    let answered = outcomes
        .iter()
        .filter(|(_, outcome)| *outcome != Err(kind))
        .collect::<Vec<_>>();
    assert!(answered.is_empty(), "expected {kind:?}: {answered:#?}");
}

fn fetch(reach: HistoryReach, anchor_hints: &[&str]) -> GitRead {
    GitRead::Fetch {
        wants: Default::default(),
        anchor_hints: anchor_hints.iter().map(|oid| oid.to_string()).collect(),
        fetched: Vec::new(),
        negotiation: None,
        plain: None,
        reach,
    }
}

fn git_reads(shallow: &str) -> [(&'static str, GitRead); 4] {
    [
        ("git list", GitRead::List(RequestRefs::Skip, None)),
        ("git fetch", fetch(HistoryReach::Recent, &[])),
        ("git clone", fetch(HistoryReach::Full, &[])),
        ("git unshallow", fetch(HistoryReach::Full, &[shallow])),
    ]
}

pub(super) struct PausedReads {
    pub(super) stored: Arc<dyn ObjectBackend>,
    pub(super) reached: tokio::sync::Semaphore,
    pub(super) released: tokio::sync::Semaphore,
}

#[async_trait::async_trait]
impl ObjectBackend for PausedReads {
    async fn put(&self, key: &str, bytes: Bytes) -> Result<(), BackendError> {
        self.stored.put(key, bytes).await
    }

    async fn begin(&self, key: &str) -> Result<MultipartUpload, BackendError> {
        self.stored.begin(key).await
    }

    async fn upload_part(
        &self,
        upload: &MultipartUpload,
        part_number: i32,
        bytes: Bytes,
    ) -> Result<UploadedPart, BackendError> {
        self.stored.upload_part(upload, part_number, bytes).await
    }

    async fn complete(
        &self,
        upload: MultipartUpload,
        parts: Vec<UploadedPart>,
    ) -> Result<(), BackendError> {
        self.stored.complete(upload, parts).await
    }

    async fn abort(&self, upload: MultipartUpload) -> Result<(), BackendError> {
        self.stored.abort(upload).await
    }

    async fn abort_incomplete(&self, key: &str) -> Result<(), BackendError> {
        self.stored.abort_incomplete(key).await
    }

    async fn read(&self, key: &str) -> Result<RemoteReader, BackendError> {
        self.reached.add_permits(1);
        self.released.acquire().await.unwrap().forget();
        self.released.add_permits(1);
        self.stored.read(key).await
    }

    async fn delete(&self, key: &str) -> Result<(), BackendError> {
        self.stored.delete(key).await
    }
}

struct DecidedReader<'a> {
    state: &'a AppState,
    web: WebRepo,
    git: NativeGitReader,
}

impl DecidedReader<'_> {
    async fn read_everything(&self, update: &str, path: &str) -> Outcomes {
        let (state, repo) = (self.state, &self.web);
        let path = &ScopePath::parse(path).unwrap();
        let history = web::history_page(state, repo, HistoryFeed::All, None, None);
        let mut outcomes = vec![
            ("files", stored(web::files(state, repo).await)),
            (
                "files at update",
                json(web::files_at(state, repo, update).await),
            ),
            ("languages", stored(web::languages(state, repo).await)),
            (
                "file",
                json(web::file_content(state, repo, None, path).await),
            ),
            (
                "file at update",
                json(web::file_content(state, repo, Some(update), path).await),
            ),
            ("history", json(history.await)),
            (
                "history entry",
                json(web::history_entry(state, repo, update).await),
            ),
            (
                "history diff",
                json(web::history_file_diff(state, repo, update, path).await),
            ),
        ];
        for (name, read) in git_reads(&"a".repeat(40)) {
            let read = git_bridge::export_for_read(state, &self.git, read).await;
            outcomes.push((name, json(read.map(|read| read.ref_heads))));
        }
        let shown = GitRead::List(RequestRefs::Skip, Some(RefListing::default()));
        let answer = git_bridge::answer_read(state, &self.git, shown).await;
        outcomes.push(("git answer", json(answer.map(|_| "listed"))));
        outcomes
    }
}

impl Native {
    async fn decide(&self, user_id: Option<&str>, view_name: &str) -> DecidedReader<'_> {
        let state = &self.state;
        let view = view(view_name);
        let (owner, repo) = (TEST_REPO_OWNER, TEST_REPO_NAME);
        let web = web::web_repo(state, user_id, owner, repo, Some(view.clone())).await;
        let source = state
            .metadata
            .repositories()
            .git_read_source(owner, repo, user_id)
            .await
            .unwrap()
            .unwrap();
        DecidedReader {
            state,
            web: web.ok().unwrap(),
            git: NativeGitReader::new(source, user_id.map(str::to_string), &view),
        }
    }

    async fn full_view_member(&self) -> String {
        let permissions = RepositoryMemberPermissions {
            can_push: false,
            can_change_file_visibility: false,
            view: view("private"),
        };
        let identity = ("user_former", "former-member", "former@example.com");
        add_test_member(&self.state, identity, permissions).await;
        scope_user_id_for_auth_identity("clerk", identity.0)
    }

    pub(super) async fn recreate(&self, default_zone: &str, rules: &[(&str, &str)]) -> String {
        let repositories = self.state.metadata.repositories();
        let old = repositories.repository_record(TEST_REPO_ID).await;
        let old = old.unwrap().unwrap();
        let owner_id = old.owner_user_id.clone();
        repositories
            .delete_repo(
                TEST_REPO_OWNER,
                TEST_REPO_NAME,
                &old.incarnation(),
                &owner_id,
                1,
            )
            .await
            .unwrap();
        repositories
            .create_repo(CreateRepositoryCommand {
                owner_user_id: owner_id,
                name: TEST_REPO_NAME.into(),
                default_zone: zone(default_zone),
            })
            .await
            .unwrap();
        self.set_policy(default_zone, rules).await;
        let files = [("/README.md", requests::README), (NEW_SECRET, b"new\n")];
        let ops = files.map(|(path, bytes)| upsert(path, bytes));
        let request = ApplyRequest {
            ticket_id: self.prepare("private", &owner(), &ops).await.ticket_id,
            message: NEW_MESSAGE.into(),
            ops: ops.to_vec(),
            uploaded_objects: files.map(|(_, bytes)| upload(bytes)).to_vec(),
        };
        let applied: ApplyResponse = self.ok("apply", "private", &owner(), &request).await;
        applied.change_id.to_hex()
    }

    async fn seed_files(&self) -> String {
        let files: &[(&str, &[u8])] = &[
            ("/README.md", requests::README),
            ("/src/lib.rs", b"pub fn lib() {}\n"),
            ("/secret/key.txt", requests::KEY),
        ];
        let pushed = self.push_files("private", &owner(), files).await;
        pushed.change_id.to_hex()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_former_members_unfinished_reads_never_see_the_recreated_repository() {
    let native = native().await;
    native.seed_files().await;
    let former = native.full_view_member().await;
    let reader = native.decide(Some(&former), "private").await;

    let update = native.recreate("public", SAME_RULES).await;

    let outcomes = reader.read_everything(&update, NEW_SECRET).await;
    assert_all_refused(&outcomes, ErrorKind::NotFound);

    let owner_id = test_owner_id();
    let current = native.decide(Some(&owner_id), "private").await;
    let outcomes = current.read_everything(&update, NEW_SECRET).await;
    assert!(
        outcomes.iter().all(|(_, read)| read.is_ok()),
        "{outcomes:?}"
    );
    for (read, needle) in [("files", NEW_SECRET), ("history", NEW_MESSAGE)] {
        let found = outcomes.iter().find(|(name, _)| *name == read).unwrap();
        assert!(found.1.as_ref().unwrap().contains(needle), "{found:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_anonymous_unfinished_read_of_a_repository_recreated_as_private_is_not_found() {
    let native = native().await;
    native.seed_files().await;
    let reader = native.decide(None, "public").await;

    let update = native.recreate("private", &[]).await;

    let outcomes = reader.read_everything(&update, "/README.md").await;
    assert_all_refused(&outcomes, ErrorKind::NotFound);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unfinished_reads_stop_at_a_narrowed_policy_and_the_next_read_follows_it() {
    let native = native().await;
    let update = native.seed_files().await;
    let reader = native.decide(None, "public").await;
    let outcomes = reader.read_everything(&update, "/src/lib.rs").await;
    assert!(
        outcomes.iter().all(|(_, read)| read.is_ok()),
        "{outcomes:?}"
    );

    native
        .set_rules(&[("/secret/**", "private"), ("/src/**", "private")])
        .await;
    let outcomes = reader.read_everything(&update, "/src/lib.rs").await;
    assert_all_refused(&outcomes, ErrorKind::Conflict);

    let next = native.decide(None, "public").await;
    let files = web::files(&native.state, &next.web).await.unwrap();
    assert_eq!(listed(&files), ["/README.md"]);
    let outcomes = next.read_everything(&update, "/README.md").await;
    assert!(
        outcomes.iter().all(|(_, read)| read.is_ok()),
        "{outcomes:?}"
    );
    let outcomes = reader.read_everything(&update, "/src/lib.rs").await;
    assert_all_refused(&outcomes, ErrorKind::Conflict);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn file_lists_and_languages_are_built_once_per_view_and_push() {
    let native = native().await;
    native.seed_files().await;
    let state = &native.state;
    let owner_id = test_owner_id();
    let full = native.decide(Some(&owner_id), "private").await.web;
    let (files, languages, again) = tokio::join!(
        web::files(state, &full),
        web::languages(state, &full),
        web::files(state, &full),
    );
    let (files, languages) = (files.unwrap(), languages.unwrap());
    let same = |left: &StoredJson, right: &StoredJson| left.bytes.as_ptr() == right.bytes.as_ptr();
    assert!(same(&files, &again.unwrap()));
    assert!(same(&files, &web::files(state, &full).await.unwrap()));
    assert!(same(
        &languages,
        &web::languages(state, &full).await.unwrap()
    ));

    let anyone = native.decide(None, "public").await.web;
    let public = web::files(state, &anyone).await.unwrap();
    assert_eq!(listed(&public), ["/README.md", "/src/lib.rs"]);
    native
        .push_files("private", &owner(), &[("/secret/next.txt", b"next\n")])
        .await;
    let pushed = web::files(state, &full).await.unwrap();
    assert!(listed(&pushed).contains(&"/secret/next.txt".to_string()));
    assert!(same(&public, &web::files(state, &anyone).await.unwrap()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_push_during_a_file_list_build_is_never_kept_as_the_files_before_it() {
    let native = native().await;
    native.seed_files().await;
    let state = &native.state;
    let reader = native.decide(None, "public").await.web;
    let public = [zone("public")];
    let vcs = state.metadata.native_vcs();
    let before = vcs.zone_manifest_ids(TEST_REPO_ID, &public).await.unwrap();
    let late = "/src/late.rs";

    let push = {
        let native = native.clone();
        Box::pin(async move {
            native
                .push_files("private", &owner(), &[(late, b"late\n")])
                .await;
        }) as futures_util::future::BoxFuture<'static, ()>
    };
    let raced = crate::vcs::AFTER_VIEW_FILES_LOOKUP
        .scope(std::cell::Cell::new(Some(push)), web::files(state, &reader))
        .await
        .unwrap();
    assert_eq!(
        listed(&raced),
        ["/README.md", "/src/late.rs", "/src/lib.rs"]
    );

    let path = ScopePath::parse(late).unwrap();
    native
        .push("private", &owner(), &[DeltaOp::Delete { path }], vec![])
        .await;
    let after = vcs.zone_manifest_ids(TEST_REPO_ID, &public).await.unwrap();
    assert_eq!(after, before);
    let files = web::files(state, &reader).await.unwrap();
    assert_eq!(listed(&files), ["/README.md", "/src/lib.rs"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unfinished_request_reads_stop_at_a_narrowed_policy_and_a_recreated_repository() {
    let native = native().await;
    native.seed_files().await;
    let state = &native.state;
    let bearer = owner();
    let id = native.start_request_id(&bearer, "draft", "private").await;
    native
        .revise_files(("private", &bearer), &id, &[("/src/lib.rs", b"changed\n")])
        .await;
    let owner_id = test_owner_id();
    let policy = state
        .metadata
        .repositories()
        .repository_read_policy(TEST_REPO_OWNER, TEST_REPO_NAME, Some(&owner_id))
        .await
        .unwrap()
        .unwrap();
    let requests = state.metadata.requests();
    let request = requests.request_by_id(&id).await.unwrap().unwrap();
    let revision = requests.latest_request_revision(&id).await.unwrap();
    let revision = revision.unwrap();
    let (reader, path) = (view("private"), ScopePath::parse("/src/lib.rs").unwrap());
    let reading = (&reader, &request, &revision);
    let read_everything = || async {
        let range = RequestDiffRange::Request;
        let target = (&request, &revision);
        let selection = RequestRevisionSelection {
            comparison: None,
            revision: None,
            commit: None,
            files: Default::default(),
        };
        let listed = request_reads::list_revisions(state, &policy, &request, selection).await;
        let changed = request_reads::changed_file(state, &policy, target, range, &path).await;
        vec![
            (
                "request files",
                json(request_reads::files(state, &policy, reading).await),
            ),
            (
                "request file",
                json(request_reads::file(state, &policy, reading, &path).await),
            ),
            ("request diff", json(changed)),
            (
                "request revisions",
                json(listed.map(|listed| listed.revisions.len())),
            ),
        ]
    };
    let outcomes = read_everything().await;
    assert!(
        outcomes.iter().all(|(_, read)| read.is_ok()),
        "{outcomes:?}"
    );

    native
        .set_rules(&[("/secret/**", "private"), ("/src/**", "private")])
        .await;
    assert_all_refused(&read_everything().await, ErrorKind::Conflict);
    native.recreate("public", SAME_RULES).await;
    assert_all_refused(&read_everything().await, ErrorKind::NotFound);
}

impl Native {
    async fn recorded_commits(&self, incarnation_id: &str) -> Vec<NativeGitAnchor> {
        let target = NativeAnchorTarget {
            repo_id: TEST_REPO_ID,
            incarnation_id,
            scope: NativeAnchorScope::View("private"),
        };
        let vcs = self.state.metadata.native_vcs();
        let found = vcs.git_anchors(target, Default::default()).await;
        found.unwrap().chain
    }

    async fn hold_commit(&self, incarnation_id: &str, commit: &NativeGitAnchor) {
        let held = format!(
            "DELETE FROM scope_vcs_git_anchors WHERE incarnation_id = '{incarnation_id}';
             INSERT INTO scope_vcs_git_anchors
             VALUES ('{TEST_REPO_ID}', '{incarnation_id}', 'private', '{}', {}, '{}', '{}')",
            native_state_key(&commit.zone_seqs),
            commit.repo_seq,
            commit.git_oid,
            commit.commit_object,
        );
        self.sql(&held).await;
    }

    async fn current_policy(&self) -> String {
        let opened = self.open("private", &owner()).await;
        opened.policy_digest.unwrap()
    }

    async fn drafted_request(&self) -> String {
        let id = self.start_request_id(&owner(), "draft", "private").await;
        let files: &[(&str, &[u8])] = &[("/draft", b"draft\n")];
        let revised = self.revise_files(("private", &owner()), &id, files).await;
        revised.revision_id
    }

    async fn saved_tips(
        &self,
        scope: NativeRequestTipScope<'_>,
        revision_id: &str,
    ) -> Vec<NativeRequestGitTip> {
        let vcs = self.state.metadata.native_vcs();
        let saved = vcs.request_git_tips(scope, vec![revision_id.to_string()]);
        saved.await.unwrap()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unfinished_git_reads_leave_the_recreated_repositorys_commits_alone() {
    let native = native().await;
    let clone = || fetch(HistoryReach::Full, &[]);
    let mut stale = native.state.clone();
    stale.blob_packs = Arc::new(BlobPacks::new(u64::MAX));
    let files: &[(&str, &[u8])] = &[("/README.md", requests::README), ("/old.txt", b"new\n")];
    native.push_files("private", &owner(), files).await;
    let former = native.full_view_member().await;
    let reader = native.decide(Some(&former), "private").await;
    let fetched = git_bridge::export_for_read(&stale, &reader.git, clone()).await;
    assert!(fetched.is_ok());
    let old = native.incarnation().await;
    let loaded = native.recorded_commits(&old).await;
    assert_eq!(loaded.len(), 1);

    native.recreate("public", SAME_RULES).await;
    let new = native.incarnation().await;
    let list = GitRead::List(RequestRefs::Skip, None);
    for (name, read) in git_reads(&loaded[0].git_oid) {
        let refused = git_bridge::export_for_read(&stale, &reader.git, read).await;
        assert_eq!(refused.err().unwrap().kind, ErrorKind::NotFound, "{name}");
        assert!(native.recorded_commits(&old).await.is_empty(), "{name}");
    }

    let owner_id = test_owner_id();
    let current = native.decide(Some(&owner_id), "private").await;
    let listed = git_bridge::export_for_read(&native.state, &current.git, list).await;
    assert!(listed.is_ok());
    let kept = native.recorded_commits(&new).await;
    assert_eq!(kept.len(), 1);
    native.hold_commit(&old, &loaded[0]).await;
    for (name, read) in git_reads(&loaded[0].git_oid) {
        let refused = git_bridge::export_for_read(&stale, &reader.git, read).await;
        assert_eq!(refused.err().unwrap().kind, ErrorKind::NotFound, "{name}");
        assert_eq!(native.recorded_commits(&new).await, kept, "{name}");
        assert_eq!(native.recorded_commits(&old).await, loaded, "{name}");
    }

    native.hold_commit(&new, &loaded[0]).await;
    let repaired = git_bridge::export_for_read(&native.state, &current.git, clone()).await;
    assert!(repaired.is_ok());
    assert_eq!(native.recorded_commits(&new).await, kept);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recreated_repository_never_lists_or_serves_the_old_ones_request_commits() {
    let native = native().await;
    let owner_id = test_owner_id();
    native.seed_files().await;
    let old_revision = native.drafted_request().await;
    let policy = native.current_policy().await;
    let stale = native.decide(Some(&owner_id), "private").await;
    let list = || GitRead::List(RequestRefs::Every, None);
    let listed = git_bridge::export_for_read(&native.state, &stale.git, list()).await;
    let old_commit = listed.ok().unwrap().ref_heads["refs/requests/draft"].clone();
    let old = native.incarnation().await;
    let old_scope = NativeRequestTipScope {
        repo_id: TEST_REPO_ID,
        incarnation_id: &old,
        view_id: "private",
        policy_digest: &policy,
    };
    let saved = native.saved_tips(old_scope, &old_revision).await;
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].git_oid, old_commit);

    native.recreate("public", SAME_RULES).await;
    assert_eq!(native.current_policy().await, policy);
    assert!(native.saved_tips(old_scope, &old_revision).await.is_empty());
    let revision = native.drafted_request().await;
    let late = NativeRequestGitTip {
        revision_id: revision.clone(),
        ..saved[0].clone()
    };
    let vcs = native.state.metadata.native_vcs();
    let written = vcs.record_request_git_tips(old_scope, vec![late.clone()]);
    written.await.unwrap();
    assert!(native.saved_tips(old_scope, &revision).await.is_empty());

    let kept_from_the_old_repository = format!(
        "INSERT INTO scope_vcs_request_git_tips
         (repo_id, incarnation_id, view_id, policy_digest, revision_id, git_oid, parent_oid,
          tree_oid)
         VALUES ('{TEST_REPO_ID}', '{old}', 'private', '{policy}', '{revision}', '{}', '{}', '{}')",
        late.git_oid, late.parent_oid, late.tree_oid,
    );
    native.sql(&kept_from_the_old_repository).await;
    let new = native.incarnation().await;
    let new_scope = NativeRequestTipScope {
        incarnation_id: &new,
        ..old_scope
    };
    assert!(native.saved_tips(new_scope, &revision).await.is_empty());
    let found = vcs.request_git_tip_by_oid(new_scope, &old_commit);
    assert!(found.await.unwrap().is_none());
    let mut restarted = native.state.clone();
    restarted.request_tips = Arc::new(TipIndex::default());
    let fetch_old = || GitRead::Fetch {
        wants: [old_commit.clone()].into(),
        anchor_hints: Default::default(),
        fetched: Vec::new(),
        negotiation: None,
        plain: None,
        reach: HistoryReach::Recent,
    };
    let current = native.decide(Some(&owner_id), "private").await;
    for state in [&native.state, &restarted] {
        for read in [list(), fetch_old()] {
            let refused = git_bridge::export_for_read(state, &stale.git, read).await;
            assert_eq!(refused.err().unwrap().kind, ErrorKind::NotFound);
        }
        for read in [list(), fetch_old()] {
            let served = git_bridge::export_for_read(state, &current.git, read).await;
            let served = served.ok().unwrap();
            assert!(!served.ref_heads.values().any(|oid| *oid == old_commit));
            assert!(!served.commit_seqs.contains_key(&old_commit));
        }
    }
    let saved = native.saved_tips(new_scope, &revision).await;
    assert_eq!(saved.len(), 1);
    assert_ne!(saved[0].git_oid, old_commit);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_long_history_read_is_refused_when_the_repository_is_recreated_midway() {
    let native = native().await;
    let large = slabs::large(300 * 1024, 5);
    let files = [("/large", large.as_slice())];
    native.push_files("private", &owner(), &files).await;
    for commit in 0..150 {
        let line = format!("line {commit}\n");
        let files = [("/log.txt", line.as_bytes())];
        native.push_files("private", &owner(), &files).await;
    }
    let owner_id = test_owner_id();
    let reader = native.decide(Some(&owner_id), "private").await;
    let list = GitRead::List(RequestRefs::Skip, None);
    let listed = git_bridge::export_for_read(&native.state, &reader.git, list).await;
    assert_eq!(listed.unwrap().commit_seqs.len(), 151);
    let old = native.incarnation().await;
    let paused = Arc::new(PausedReads {
        stored: native.state.object_backend.clone(),
        reached: tokio::sync::Semaphore::new(0),
        released: tokio::sync::Semaphore::new(0),
    });
    let mut state = native.state.clone();
    state.object_backend = paused.clone();
    state.slab_reads = Arc::new(SlabReads::new(false));
    state.blob_packs = Arc::new(BlobPacks::new(u64::MAX));

    let clone = fetch(HistoryReach::Full, &[]);
    let read = git_bridge::export_for_read(&state, &reader.git, clone);
    let recreate = async {
        paused.reached.acquire().await.unwrap().forget();
        native.recreate("public", SAME_RULES).await;
        paused.released.add_permits(1);
    };
    let (read, ()) = tokio::join!(read, recreate);
    assert_eq!(read.err().unwrap().kind, ErrorKind::NotFound);
    assert!(native.recorded_commits(&old).await.is_empty());
}
