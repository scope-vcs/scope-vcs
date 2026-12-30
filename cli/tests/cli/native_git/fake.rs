use crate::support::*;
use axum::{
    Json, Router,
    body::Bytes,
    extract::{OriginalUri, Path as UriPath, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{any, get, post},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::sync::Semaphore;

pub(super) const NATIVE_HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
pub(super) const VIEWS: [&str; 2] = ["private", "public"];

#[derive(Clone)]
struct Revision {
    tree: String,
    message: String,
    main: String,
    parent: Option<(String, usize)>,
    number: usize,
}

#[derive(Default)]
struct Exports {
    main: String,
    revisions: BTreeMap<String, Revision>,
    refs: BTreeMap<(String, String), String>,
    heads: usize,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Connection {
    #[default]
    Up,
    LosesPush,
    LosesReply,
    GoesDownAfterPush,
    Down,
}

type Interruption = Box<dyn FnOnce(&Fake) + Send>;

#[derive(Clone)]
pub(super) struct Fake {
    git_root: PathBuf,
    pub(super) requests: Arc<Mutex<BTreeMap<String, Value>>>,
    visibility: Arc<Mutex<Value>>,
    pub(super) config: Arc<Mutex<Value>>,
    pub(super) max_push_bytes: Arc<Mutex<Option<u64>>>,
    pub(super) seen: Arc<Mutex<Vec<String>>>,
    pub(super) reject_reparent: Arc<Mutex<bool>>,
    pub(super) fail_state: Arc<Mutex<bool>>,
    pub(super) connection: Arc<Mutex<Connection>>,
    pub(super) lacks_objects: Arc<Mutex<bool>>,
    pub(super) uploads: Arc<Mutex<Vec<usize>>>,
    pub(super) evaluating_checks: Arc<Mutex<bool>>,
    pub(super) fetching_elsewhere: Arc<Mutex<Option<PathBuf>>>,
    pub(super) before_state: Arc<Mutex<Option<Interruption>>>,
    pub(super) finished_import_checks: Arc<Semaphore>,
    pub(super) listings: Arc<AtomicUsize>,
    pub(super) moved_to: Arc<Mutex<Option<String>>>,
    pub(super) sign_ins_seen: Arc<AtomicUsize>,
    exports: Arc<Mutex<Exports>>,
}

pub(super) struct Native {
    workspace: TempDir,
    pub(super) fake: Fake,
    server: TestServer,
}

fn config_json() -> Value {
    json!({
        "kind": "scope.repo-config",
        "version": 5,
        "zones": ["public", "private"],
        "views": [
            {"id": "public", "name": "Public", "zones": ["public"], "readers": "anyone"},
            {"id": "private", "name": "Private", "zones": "all", "readers": "assigned"},
        ],
        "files": {"default": "private", "rules": []},
        "history": {"rewrites": []},
    })
}

pub(super) fn summary(name: &str, base: Value, author: &str, view: &str) -> Value {
    let own = author == "usr_test";
    json!({
        "id": format!("req_{name}"), "handle": name, "title": name, "description_markdown": "",
        "author_user_id": author, "author_role": "Owner", "view": view,
        "change": {"branch_name": name, "base": base, "base_version": 1, "stack_status": "main", "stack_depth": 1, "main_ancestor_oid": NATIVE_HEAD, "head_oid": NATIVE_HEAD, "pushed_at_unix": 1},
        "state": "Open", "activity_version": 0, "submitted_at_unix": 1, "closed_at_unix": null, "closed_by_user_id": null,
        "merged_at_unix": null, "merged_by_user_id": null, "merged_head_oid": null, "merged_main_oid": null,
        "created_at_unix": 1, "updated_at_unix": 2, "invitees": [],
        "permissions": {"can_view_activity": false, "can_open_discussion": false, "can_reply_to_discussion": false, "can_wait_after_reply": false, "can_comment_on_change": false, "can_edit_identity": own, "can_read_change": true, "can_pull_branch": true, "can_push_branch": own, "can_submit": own, "can_start_work": false, "can_release_work": false, "can_attach_change": false, "can_manage_invitees": false, "can_leave_request": false, "can_close": own, "can_reopen": false, "can_merge": true},
        "mergeability": {"status": "ChecksPending", "current_main_oid": NATIVE_HEAD, "request_head_oid": NATIVE_HEAD, "reason": null},
    })
}

pub(super) fn checks(id: &str) -> Value {
    json!({"request_id": id, "head_oid": NATIVE_HEAD, "state": "started", "message": null, "outcome": "pending", "checks": [], "can_approve": false, "github_push": {"state": "sending", "branch": format!("scope/requests/{id}"), "error": null}, "changes_github_workflows": false, "changes_build_scripts": false, "private_request_on_public_github": false, "review_bots": [], "review_bots_enforced": false, "mergeability": {"status": "ChecksPending", "current_main_oid": NATIVE_HEAD, "request_head_oid": NATIVE_HEAD, "reason": null}})
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .envs([
            ("GIT_AUTHOR_NAME", "owner"),
            ("GIT_AUTHOR_EMAIL", "owner@users.noreply.scopevcs.com"),
            ("GIT_AUTHOR_DATE", "@1 +0000"),
            ("GIT_COMMITTER_NAME", "owner"),
            ("GIT_COMMITTER_EMAIL", "owner@users.noreply.scopevcs.com"),
            ("GIT_COMMITTER_DATE", "@1 +0000"),
        ])
        .output()
        .unwrap();
    output
        .status
        .success()
        .then(|| String::from_utf8(output.stdout).unwrap().trim().to_string())
}

fn access() -> Value {
    json!({"actor": "Owner", "view": "private", "can_push": true, "can_change_file_visibility": true, "can_manage_members": true, "can_delete_repo": true})
}

impl Fake {
    fn record(&self, entry: String) {
        self.seen.lock().unwrap().push(entry);
    }

    pub(super) fn find(&self, reference: &str) -> Option<Value> {
        let requests = self.requests.lock().unwrap();
        requests
            .values()
            .find(|request| request["id"] == reference || request["handle"] == reference)
            .cloned()
    }

    pub(super) fn bare(&self, view: &str) -> PathBuf {
        self.git_root.join(view).join("owner/repo")
    }

    fn sync_main(&self, exports: &mut Exports) {
        let moved = VIEWS.iter().find_map(|view| {
            let main = git(&self.bare(view), &["rev-parse", "refs/heads/main"])?;
            (main != exports.main).then_some((*view, main))
        });
        let Some((source, main)) = moved else {
            return;
        };
        for view in VIEWS.iter().filter(|view| **view != source) {
            let destination = self.bare(view);
            let refspec = "refs/heads/main:refs/heads/main";
            git(
                &self.bare(source),
                &[
                    "push",
                    "--quiet",
                    "--force",
                    destination.to_str().unwrap(),
                    refspec,
                ],
            )
            .unwrap();
        }
        exports.main = main;
    }

    fn record_revision(&self, exports: &mut Exports, view: &str, name: &str, pushed: &str) {
        let bare = self.bare(view);
        let mut requests = self.requests.lock().unwrap();
        let base = requests
            .get(name)
            .map(|request| request["change"]["base"].clone());
        let parent = base
            .filter(|base| base["kind"] == "request")
            .and_then(|base| {
                let id = base["request_id"].as_str()?.to_string();
                requests
                    .values()
                    .find(|request| request["id"] == id.as_str())
                    .cloned()
            })
            .and_then(|parent| {
                let parent_name = parent["handle"].as_str()?.to_string();
                let revision = exports.revisions.get(&parent_name)?;
                Some((parent_name, revision.number, revision.main.clone()))
            });
        let main = match &parent {
            Some((_, _, main)) => main.clone(),
            None => git(&bare, &["merge-base", "refs/heads/main", pushed]).unwrap(),
        };
        let number = exports
            .revisions
            .get(name)
            .map_or(1, |known| known.number + 1);
        let revision = Revision {
            tree: git(&bare, &["rev-parse", &format!("{pushed}^{{tree}}")]).unwrap(),
            message: git(&bare, &["log", "-1", "--format=%B", pushed]).unwrap(),
            main,
            parent: parent.map(|(name, number, _)| (name, number)),
            number,
        };
        exports.revisions.insert(name.to_string(), revision);
        exports.heads += 1;
        if let Some(request) = requests.get_mut(name) {
            request["change"]["head_oid"] = json!(format!("{:040x}", exports.heads));
            request["change"]["pushed_at_unix"] = json!(1);
            let version = request["activity_version"].as_u64().unwrap();
            request["activity_version"] = json!(version + 1);
        }
    }

    fn view_of(&self, name: &str) -> String {
        let requests = self.requests.lock().unwrap();
        requests
            .get(name)
            .and_then(|request| request["view"].as_str())
            .unwrap_or("private")
            .to_string()
    }

    fn depth(exports: &Exports, name: &str) -> usize {
        let mut depth = 0;
        let mut current = exports.revisions.get(name);
        while let Some((parent, _)) = current.and_then(|revision| revision.parent.as_ref()) {
            depth += 1;
            current = exports.revisions.get(parent);
        }
        depth
    }

    fn export(&self, exports: &mut Exports) {
        let mut names = exports.revisions.keys().cloned().collect::<Vec<_>>();
        names.sort_by_key(|name| Self::depth(exports, name));
        for name in names {
            let view = self.view_of(&name);
            let revision = exports.revisions[&name].clone();
            let parent = revision
                .parent
                .as_ref()
                .filter(|(parent, number)| exports.revisions[parent].number == *number)
                .and_then(|(parent, _)| {
                    let key = (view.clone(), format!("refs/requests/{parent}"));
                    exports.refs.get(&key).cloned()
                })
                .unwrap_or(revision.main.clone());
            let bare = self.bare(&view);
            let args = [
                "commit-tree",
                &revision.tree,
                "-p",
                &parent,
                "-m",
                &revision.message,
            ];
            let commit = git(&bare, &args).unwrap();
            let git_ref = format!("refs/requests/{name}");
            git(&bare, &["update-ref", &git_ref, &commit]).unwrap();
            exports.refs.insert((view, git_ref), commit);
        }
    }

    fn select_base(&self, selection: &str, parent_head: &str) {
        let base = match selection.split_once(':') {
            Some(("main", oid)) => json!({"kind": "main", "review_base_oid": oid}),
            Some(("request", pin)) => {
                let (request_id, revision_id) = pin.split_once('@').unwrap();
                json!({"kind": "request", "request_id": request_id, "revision_id": revision_id, "head_oid": parent_head})
            }
            _ => return,
        };
        let exports = self.exports.lock().unwrap();
        for view in VIEWS {
            let format = "--format=%(refname) %(objectname)";
            let listed = git(&self.bare(view), &["for-each-ref", format, "refs/requests"]).unwrap();
            for line in listed.lines() {
                let (git_ref, oid) = line.split_once(' ').unwrap();
                let key = (view.to_string(), git_ref.to_string());
                if exports.refs.get(&key).map(String::as_str) == Some(oid) {
                    continue;
                }
                let name = git_ref.strip_prefix("refs/requests/").unwrap();
                let mut requests = self.requests.lock().unwrap();
                if let Some(change) = requests.get_mut(name).map(|request| &mut request["change"]) {
                    let version = change["base_version"].as_u64().unwrap_or(1) + 1;
                    change["base"] = base.clone();
                    change["base_version"] = json!(version);
                }
            }
        }
    }

    pub(super) fn sync(&self) {
        let mut exports = self.exports.lock().unwrap();
        self.sync_main(&mut exports);
        for view in VIEWS {
            let bare = self.bare(view);
            let listed = git(
                &bare,
                &[
                    "for-each-ref",
                    "--format=%(refname) %(objectname)",
                    "refs/requests",
                ],
            )
            .unwrap();
            for line in listed.lines() {
                let (git_ref, oid) = line.split_once(' ').unwrap();
                let key = (view.to_string(), git_ref.to_string());
                if exports.refs.get(&key).map(String::as_str) != Some(oid) {
                    let name = git_ref.strip_prefix("refs/requests/").unwrap();
                    self.record_revision(&mut exports, view, name, oid);
                }
            }
        }
        self.export(&mut exports);
    }
}

async fn repository(State(fake): State<Fake>, headers: HeaderMap) -> Json<Value> {
    fake.record("GET repo".into());
    let host = headers[axum::http::header::HOST].to_str().unwrap();
    Json(repository_response(json!({
        "vcs_backend": "native",
        "git_remote_url": format!("http://{host}/git/private/owner/repo"),
        "access": access(),
        "max_push_bytes": *fake.max_push_bytes.lock().unwrap(),
    })))
}

async fn repo_config(State(fake): State<Fake>) -> Json<Value> {
    fake.record("GET config".into());
    let config = fake.config.lock().unwrap().clone();
    let parsed: scope_domain::repo_config::RepoConfig =
        serde_json::from_value(config.clone()).unwrap();
    Json(json!({
        "config": config,
        "config_hash": scope_domain::repo_config::repo_config_fingerprint(&parsed).unwrap(),
        "lifecycle_state": "Ready",
        "access": access(),
        "max_push_bytes": *fake.max_push_bytes.lock().unwrap(),
        "head_oid": null,
        "vcs_backend": "native",
    }))
}

async fn propose_visibility(
    State(fake): State<Fake>,
    OriginalUri(uri): OriginalUri,
    Json(body): Json<Value>,
) -> Json<Value> {
    fake.record(format!(
        "POST visibility {}",
        uri.query().unwrap_or_default()
    ));
    let request = json!({
        "id": "vis_test", "reason": body["reason"], "author": "owner", "needs_another_reviewer":false,
        "created_at_unix": 1, "status": "open", "changes": [], "stale": false,
        "before": fake.config.lock().unwrap()["files"], "after": body["files"],
    });
    *fake.visibility.lock().unwrap() = request.clone();
    Json(request)
}

async fn read_visibility(State(fake): State<Fake>, OriginalUri(uri): OriginalUri) -> Json<Value> {
    let request = fake.visibility.lock().unwrap();
    if uri.query() == Some("id=vis_test") {
        Json(json!({"requests":[],"detail":*request}))
    } else {
        Json(json!({"requests":[*request]}))
    }
}

async fn decide_visibility(State(fake): State<Fake>, Json(body): Json<Value>) -> Json<Value> {
    let mut request = fake.visibility.lock().unwrap();
    request["status"] = if body["approve"] == true {
        "approved"
    } else {
        "declined"
    }
    .into();
    Json(request.clone())
}

async fn start(State(fake): State<Fake>, Json(body): Json<Value>) -> Json<Value> {
    fake.record(format!("POST request {body}"));
    let name = body["name"].as_str().unwrap();
    let base = if body["base"].is_null() {
        json!({"kind": "main", "review_base_oid": NATIVE_HEAD})
    } else {
        body["base"].clone()
    };
    let view = body["view"].as_str().unwrap_or("private");
    let mut request = summary(name, base, "usr_test", view);
    request["change"]["pushed_at_unix"] = Value::Null;
    fake.requests
        .lock()
        .unwrap()
        .insert(name.to_string(), request.clone());
    Json(json!({"request": request}))
}

async fn show(State(fake): State<Fake>, UriPath(reference): UriPath<String>) -> Response {
    fake.record("GET request".into());
    match fake.find(&reference) {
        Some(request) => Json(request_detail(request)).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn merge_request(
    State(fake): State<Fake>,
    UriPath(id): UriPath<String>,
    Json(body): Json<Value>,
) -> Json<Value> {
    fake.record(format!("POST merge {body}"));
    let mut request = fake.find(&id).unwrap();
    request["state"] = json!("Merged");
    Json(json!({"request": request}))
}

async fn request_state(State(fake): State<Fake>, UriPath(id): UriPath<String>) -> Response {
    fake.record("GET state".into());
    if *fake.fail_state.lock().unwrap() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let interruption = fake.before_state.lock().unwrap().take();
    if let Some(interrupt) = interruption {
        interrupt(&fake);
    }
    let mut checks = checks(&id);
    if std::mem::take(&mut *fake.evaluating_checks.lock().unwrap()) {
        checks["state"] = Value::Null;
        checks["github_push"] = Value::Null;
    }
    match fake.find(&id).filter(|request| request["id"] == id) {
        Some(request) => Json(json!({
            "viewer": null,
            "detail": request_detail(request),
            "checks": checks,
            "auto_merge": {"request_id": id, "revision_id": null, "head_oid": null, "intent": null, "waiting_reason": null, "can_enable": false, "can_cancel": false},
        }))
        .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn revisions(UriPath(reference): UriPath<String>) -> Json<Value> {
    Json(
        json!({"comparison": null, "review_revision_id": format!("rev_{reference}"), "revisions": [], "has_earlier_revisions": false}),
    )
}

async fn request_checks(
    State(fake): State<Fake>,
    UriPath(reference): UriPath<String>,
) -> Json<Value> {
    fake.record("GET checks".into());
    Json(checks(&reference))
}

async fn import_check(State(fake): State<Fake>) -> Json<Value> {
    fake.finished_import_checks
        .acquire()
        .await
        .unwrap()
        .forget();
    let broken = json!({
        "source_path": "src/a.ts", "target_path": "internal/c.ts", "source_label": "public",
        "target_label": "private", "severity": "Anyone", "exposed_views": ["public"],
    });
    Json(json!({"status": "Ready", "error": null, "diff": {
        "base_commit_oid": NATIVE_HEAD, "head_commit_oid": NATIVE_HEAD,
        "added_edges": [], "removed_edges": [], "added_edge_count": 0, "removed_edge_count": 0,
        "new_crossing_count": 1, "resolved_crossing_count": 0,
        "new_crossings": [broken], "resolved_crossings": [], "newly_unreferenced_files": [],
    }}))
}

async fn refuse(State(fake): State<Fake>, OriginalUri(uri): OriginalUri) -> Response {
    fake.record(format!("legacy {}", uri.path()));
    let body = json!({"code": "conflict", "message": "native Scope VCS does not take this call"});
    (StatusCode::CONFLICT, Json(body)).into_response()
}

async fn git_route(
    State(fake): State<Fake>,
    method: Method,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let header_text = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    };
    if headers.contains_key(header::AUTHORIZATION) {
        fake.sign_ins_seen.fetch_add(1, Ordering::SeqCst);
    }
    if let Some(origin) = &*fake.moved_to.lock().unwrap() {
        return (
            StatusCode::FOUND,
            [(header::LOCATION, format!("{origin}{uri}"))],
        )
            .into_response();
    }
    let path_info = format!("/{}", uri.path().splitn(3, '/').nth(2).unwrap());
    let receives = uri.path().ends_with("/git-receive-pack");
    if uri.path().ends_with("/git-upload-pack") {
        let wanted = body.windows(5).filter(|line| line == b"want ").count();
        (0..wanted).for_each(|_| fake.record("download".into()));
    }
    if body.windows(15).any(|line| line == b"command=ls-refs") {
        fake.listings.fetch_add(1, Ordering::SeqCst);
    }
    let connection = *fake.connection.lock().unwrap();
    if connection == Connection::Down || receives && connection == Connection::LosesPush {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let selection = header_text("scope-request-base");
    let parent_head = header_text("scope-request-parent-head");
    if receives && !selection.is_empty() {
        let version = header_text("scope-request-base-version");
        fake.record(format!("base {selection} at {version}"));
        if std::mem::take(&mut *fake.reject_reparent.lock().unwrap()) {
            return (StatusCode::CONFLICT, "selected base moved").into_response();
        }
    }
    if uri.path().ends_with("/git-upload-pack")
        && body.windows(13).any(|window| window == b"command=fetch")
        && let Some(checkout) = fake.fetching_elsewhere.lock().unwrap().take()
    {
        let remote = fake.bare("private");
        let refspec = "+refs/heads/main:refs/remotes/scope/main";
        git(
            &checkout,
            &["fetch", "--quiet", remote.to_str().unwrap(), refspec],
        )
        .unwrap();
    }
    if receives && body.len() > 4 {
        fake.uploads.lock().unwrap().push(body.len());
        if std::mem::take(&mut *fake.lacks_objects.lock().unwrap()) {
            let packet = |line: &str| format!("{:04x}{line}", line.len() + 4);
            let unpack = packet("unpack index-pack abnormal exit\n");
            let refused = packet("ng refs/requests/feature unpack failed\n");
            let report = packet(&format!("\u{1}{unpack}{refused}0000"));
            let kind = "application/x-git-receive-pack-result";
            return ([("content-type", kind)], format!("{report}0000")).into_response();
        }
    }
    let environment = [
        ("GIT_PROJECT_ROOT", fake.git_root.display().to_string()),
        ("GIT_HTTP_EXPORT_ALL", "1".into()),
        ("REMOTE_USER", "owner".into()),
        ("PATH_INFO", path_info),
        ("REQUEST_METHOD", method.to_string()),
        ("QUERY_STRING", uri.query().unwrap_or_default().into()),
        ("CONTENT_TYPE", header_text("content-type")),
        ("CONTENT_LENGTH", body.len().to_string()),
        ("HTTP_CONTENT_ENCODING", header_text("content-encoding")),
        ("GIT_PROTOCOL", header_text("git-protocol")),
    ];
    let state = fake.clone();
    let output = tokio::task::spawn_blocking(move || {
        let output = run_http_backend(&environment, &body);
        if receives {
            fake.select_base(&selection, &parent_head);
            fake.sync();
            fake.record("push".into());
        }
        output
    })
    .await
    .unwrap();
    if receives && connection != Connection::Up {
        if connection == Connection::GoesDownAfterPush {
            *state.connection.lock().unwrap() = Connection::Down;
        }
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    cgi_response(&output)
}

impl Native {
    pub(super) fn start() -> Self {
        let workspace = TempDir::new("native-git");
        let git_root = workspace.path().join("server");
        let fake = Fake {
            git_root,
            requests: Arc::default(),
            visibility: Arc::default(),
            config: Arc::new(Mutex::new(config_json())),
            max_push_bytes: Arc::default(),
            seen: Arc::default(),
            reject_reparent: Arc::default(),
            fail_state: Arc::default(),
            connection: Arc::default(),
            lacks_objects: Arc::default(),
            uploads: Arc::default(),
            evaluating_checks: Arc::default(),
            fetching_elsewhere: Arc::default(),
            before_state: Arc::default(),
            finished_import_checks: Arc::new(Semaphore::new(0)),
            listings: Arc::default(),
            moved_to: Arc::default(),
            sign_ins_seen: Arc::default(),
            exports: Arc::default(),
        };
        for view in VIEWS {
            let bare = fake.bare(view);
            fs::create_dir_all(&bare).unwrap();
            run_git(&bare, ["init", "--quiet", "--bare", "-b", "main"]);
        }
        let state = fake.clone();
        let repo = "/v1/repos/owner/repo";
        let server = TestServer::new(
            Router::new()
                .route(
                    "/v1/cli/session",
                    get(|| async { Json(session_response("usr_test", "owner", "o@example.test")) }),
                )
                .route(repo, get(repository))
                .route(&format!("{repo}/config"), get(repo_config))
                .route(
                    &format!("{repo}/visibility-requests"),
                    get(read_visibility).post(propose_visibility),
                )
                .route(&format!("{repo}/visibility-requests/preview"),post(|State(fake):State<Fake>, Json(body):Json<Value>|async move{
                    Json(json!({"preview_id":"preview1","can_publish":true,"require_independent_review":false,"changes":[],
                    "before":fake.config.lock().unwrap()["files"],"after":body["files"]}))
                }))
                .route(&format!("{repo}/visibility-requests/vis_test/decision"),post(decide_visibility))
                .route(&format!("{repo}/visibility-policy"),get(||async {Json(json!({"require_independent_review":false}))}).put(|body:Json<Value>|async move{body}))
                .route(&format!("{repo}/push-intents"), post(refuse))
                .route(&format!("{repo}/requests"), post(start))
                .route(&format!("{repo}/requests/{{reference}}"), get(show))
                .route(&format!("{repo}/requests/{{reference}}/merge"), post(merge_request))
                .route(
                    &format!("{repo}/requests/{{reference}}/changes"),
                    get(revisions),
                )
                .route(
                    &format!("{repo}/requests/{{reference}}/checks"),
                    get(request_checks),
                )
                .route(
                    &format!("{repo}/requests/{{reference}}/state"),
                    get(request_state),
                )
                .route(
                    &format!("{repo}/requests/{{reference}}/dependencies"),
                    get(import_check),
                )
                .route(
                    &format!("{repo}/requests/{{reference}}/revision-context"),
                    post(refuse),
                )
                .route("/git/{*path}", any(git_route))
                .with_state(state),
        );
        let native = Self {
            workspace,
            fake,
            server,
        };
        let seed = native.dir("seed");
        fs::create_dir_all(&seed).unwrap();
        create_repo_with_head(&seed);
        native.publish("seed", "HEAD:refs/heads/main");
        native
    }

    pub(super) fn dir(&self, name: &str) -> PathBuf {
        self.workspace.path().join(name)
    }

    pub(super) fn bare(&self) -> PathBuf {
        self.fake.bare("private")
    }

    pub(super) fn bare_in(&self, view: &str) -> PathBuf {
        self.fake.bare(view)
    }

    pub(super) fn url(&self) -> String {
        format!("{}/git/private/owner/repo", self.server.api_url)
    }

    pub(super) fn insert(&self, name: &str, request: Value) {
        self.fake
            .requests
            .lock()
            .unwrap()
            .insert(name.to_string(), request);
    }

    pub(super) fn publish(&self, dir: &str, refspec: &str) {
        let bare = self.bare();
        run_git(
            &self.dir(dir),
            [
                "push",
                "--quiet",
                "--force",
                bare.to_str().unwrap(),
                refspec,
            ],
        );
        self.fake.sync();
    }

    pub(super) fn fetch_into(&self, dir: &Path, git_ref: &str) {
        let bare = self.bare();
        run_git(dir, ["fetch", "--quiet", bare.to_str().unwrap(), git_ref]);
        run_git(dir, ["switch", "--quiet", "--detach", "FETCH_HEAD"]);
    }

    pub(super) fn remote_ref(&self, name: &str) -> Option<String> {
        self.remote_ref_in("private", name)
    }

    pub(super) fn remote_ref_in(&self, view: &str, name: &str) -> Option<String> {
        git(
            &self.bare_in(view),
            &["rev-parse", "--verify", "--quiet", name],
        )
    }

    pub(super) fn checkout(&self, name: &str) -> PathBuf {
        self.checkout_with(name, &[])
    }

    pub(super) fn shortened_checkout(&self, name: &str) -> PathBuf {
        self.checkout_with(name, &["--depth", "1"])
    }

    fn checkout_with(&self, name: &str, options: &[&str]) -> PathBuf {
        let dir = self.dir(name);
        let url = self.url();
        let clone = ["clone", "--quiet", "-o", "scope", &url, name];
        git(self.workspace.path(), &[&clone[..], options].concat()).unwrap();
        run_git(&dir, ["config", "user.email", "scope@example.test"]);
        run_git(&dir, ["config", "user.name", "Scope Test"]);
        dir
    }

    pub(super) fn command(&self, dir: &Path) -> Command {
        self.server.command(dir)
    }

    pub(super) fn signed_in_git(&self, dir: &Path, args: &[&str]) -> Output {
        let scope = self.command(dir);
        let tools = Path::new(scope.get_program()).parent().unwrap().to_owned();
        let path = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::join_paths([tools].into_iter().chain(std::env::split_paths(&path)));
        let settings = scope.get_envs();
        Command::new("git")
            .current_dir(dir)
            .envs(settings.filter_map(|(key, value)| Some((key, value?))))
            .env("PATH", path.unwrap())
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(args)
            .output()
            .unwrap()
    }

    pub(super) fn scope<const N: usize>(&self, dir: &Path, args: [&str; N]) -> Value {
        scope_json(self.server.command(dir).arg("--json").args(args))
    }

    pub(super) fn scope_error<const N: usize>(&self, dir: &Path, args: [&str; N]) -> Value {
        scope_json_error(self.server.command(dir).arg("--json").args(args))
    }

    pub(super) fn calls_after_push(&self) -> Vec<String> {
        let seen = self.fake.seen.lock().unwrap();
        let pushed = seen.iter().rposition(|entry| entry == "push").unwrap();
        seen[pushed + 1..].to_vec()
    }

    pub(super) fn downloads(&self) -> usize {
        let seen = self.fake.seen.lock().unwrap();
        seen.iter().filter(|entry| *entry == "download").count()
    }

    pub(super) fn assert_native_only(&self) {
        let seen = self.fake.seen.lock().unwrap();
        assert!(
            seen.iter().all(|entry| !entry.starts_with("legacy")),
            "{seen:?}"
        );
        for view in VIEWS {
            let refs = git_stdout(
                &self.fake.bare(view),
                ["for-each-ref", "--format=%(refname)"],
            );
            assert!(
                refs.lines()
                    .all(|name| name == "refs/heads/main" || name.starts_with("refs/requests/")),
                "{refs}"
            );
        }
    }
}

fn run_http_backend(environment: &[(&str, String)], body: &[u8]) -> Vec<u8> {
    let mut child = Command::new("git")
        .arg("http-backend")
        .envs(environment.iter().map(|(key, value)| (*key, value)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(body).unwrap();
    child.wait_with_output().unwrap().stdout
}

fn cgi_response(output: &[u8]) -> Response {
    let split = output
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .unwrap();
    let mut response = Response::builder();
    for line in String::from_utf8_lossy(&output[..split]).lines() {
        let (name, value) = line.split_once(": ").unwrap();
        response = if name.eq_ignore_ascii_case("status") {
            response.status(value[..3].parse::<u16>().unwrap())
        } else {
            response.header(name, value)
        };
    }
    response
        .body(axum::body::Body::from(output[split + 4..].to_vec()))
        .unwrap()
}
