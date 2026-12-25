use super::*;
use crate::{
    error::{ApiError, ErrorKind},
    http::responses::HistoryFeed,
    use_cases::request_revision_list::{RequestDiffRange, RequestRevisionSelection},
    vcs::{
        BlobPacks,
        git_bridge::{self, GitRead, NativeGitReader, RequestRefs},
        request_reads,
        web::{self, WebRepo},
    },
};
use scope_postgres::db::{
    CreateRepositoryCommand, NativeAnchorScope, NativeAnchorTarget, NativeGitAnchor,
    native_state_key, scope_user_id_for_auth_identity,
};

const NEW_SECRET: &str = "/secret/new-secret.txt";
const NEW_MESSAGE: &str = "rotate the launch codes";
const SAME_RULES: &[(&str, &str)] = &[("/secret/**", "private")];

type Outcomes = Vec<(&'static str, Result<String, ErrorKind>)>;

fn json<T: Serialize>(read: Result<T, ApiError>) -> Result<String, ErrorKind> {
    read.map(|read| serde_json::to_string(&read).unwrap())
        .map_err(|error| error.kind)
}

fn assert_all_refused(outcomes: &Outcomes, kind: ErrorKind) {
    let answered = outcomes
        .iter()
        .filter(|(_, outcome)| *outcome != Err(kind))
        .collect::<Vec<_>>();
    assert!(answered.is_empty(), "expected {kind:?}: {answered:#?}");
}

fn fetch() -> GitRead {
    GitRead::Fetch {
        wants: Default::default(),
        anchor_hints: Vec::new(),
        fetched: Vec::new(),
        negotiation: None,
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
        let list = GitRead::List(RequestRefs::Skip);
        let listed = git_bridge::export_for_read(state, &self.git, list).await;
        let fetched = git_bridge::export_for_read(state, &self.git, fetch()).await;
        vec![
            ("files", json(web::files(state, repo, None).await)),
            (
                "files at update",
                json(web::files(state, repo, Some(update)).await),
            ),
            ("file sizes", json(web::file_sizes(state, repo).await)),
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
            ("git list", json(listed.map(|read| read.ref_heads))),
            ("git fetch", json(fetched.map(|read| read.ref_heads))),
        ]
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

    async fn recreate(&self, default_zone: &str, rules: &[(&str, &str)]) -> String {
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
    let files = web::files(&native.state, &next.web, None).await.unwrap();
    let paths = files.iter().map(|file| file.path.as_str());
    assert_eq!(paths.collect::<Vec<_>>(), ["/README.md"]);
    let outcomes = next.read_everything(&update, "/README.md").await;
    assert!(
        outcomes.iter().all(|(_, read)| read.is_ok()),
        "{outcomes:?}"
    );
    let outcomes = reader.read_everything(&update, "/src/lib.rs").await;
    assert_all_refused(&outcomes, ErrorKind::Conflict);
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
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unfinished_git_reads_leave_the_recreated_repositorys_commits_alone() {
    let native = native().await;
    let mut stale = native.state.clone();
    stale.blob_packs = Arc::new(BlobPacks::new(u64::MAX));
    let files: &[(&str, &[u8])] = &[("/README.md", requests::README), ("/old.txt", b"new\n")];
    native.push_files("private", &owner(), files).await;
    let former = native.full_view_member().await;
    let reader = native.decide(Some(&former), "private").await;
    let fetched = git_bridge::export_for_read(&stale, &reader.git, fetch()).await;
    assert!(fetched.is_ok());
    let old = native.incarnation().await;
    let loaded = native.recorded_commits(&old).await;
    assert_eq!(loaded.len(), 1);

    native.recreate("public", SAME_RULES).await;
    let new = native.incarnation().await;
    let list = || GitRead::List(RequestRefs::Skip);
    for (name, read) in [("list", list()), ("fetch", fetch())] {
        let refused = git_bridge::export_for_read(&stale, &reader.git, read).await;
        assert_eq!(refused.err().unwrap().kind, ErrorKind::NotFound, "{name}");
        assert!(native.recorded_commits(&old).await.is_empty(), "{name}");
    }

    let owner_id = test_owner_id();
    let current = native.decide(Some(&owner_id), "private").await;
    let listed = git_bridge::export_for_read(&native.state, &current.git, list()).await;
    assert!(listed.is_ok());
    let kept = native.recorded_commits(&new).await;
    assert_eq!(kept.len(), 1);
    native.hold_commit(&old, &loaded[0]).await;
    for (name, read) in [("list", list()), ("fetch", fetch())] {
        let refused = git_bridge::export_for_read(&stale, &reader.git, read).await;
        assert_eq!(refused.err().unwrap().kind, ErrorKind::NotFound, "{name}");
        assert_eq!(native.recorded_commits(&new).await, kept, "{name}");
        assert_eq!(native.recorded_commits(&old).await, loaded, "{name}");
    }

    native.hold_commit(&new, &loaded[0]).await;
    let repaired = git_bridge::export_for_read(&native.state, &current.git, fetch()).await;
    assert!(repaired.is_ok());
    assert_eq!(native.recorded_commits(&new).await, kept);
}
