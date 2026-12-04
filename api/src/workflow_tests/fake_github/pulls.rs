use super::{FakeGitHub, GITHUB_FULL_NAME, GITHUB_REPOSITORY_ID};
use crate::git::command::run_git_output;
use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query as AxumQuery, State as AxumState},
    http::StatusCode,
    response::IntoResponse,
    routing::get,
};
use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

const APP_LOGIN: &str = "scope-checks[bot]";
const APP_COMMENT_IDS: u64 = 1_000;
const BOT_COMMENT_IDS: u64 = 2_000;
const PERSON_COMMENT_IDS: u64 = 3_000;

fn reaction(login: &str, content: &str, created_at: &str) -> serde_json::Value {
    serde_json::json!({
        "user": { "login": login },
        "content": content,
        "created_at": created_at,
    })
}

type LookupHook = Box<dyn FnOnce() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>;

#[derive(Default)]
pub(in crate::workflow_tests) struct FakePulls {
    pub(in crate::workflow_tests) pulls: Mutex<Vec<serde_json::Value>>,
    pub(in crate::workflow_tests) comments: Mutex<Vec<(u64, String)>>,
    bot_comments: Mutex<HashMap<(u64, String), (String, String)>>,
    reactions: Mutex<Vec<(u64, serde_json::Value)>>,
    person_comments: Mutex<Vec<(u64, serde_json::Value)>>,
    comment_reactions: Mutex<Vec<(u64, serde_json::Value)>>,
    reviews: Mutex<Vec<(u64, serde_json::Value)>>,
    pub(in crate::workflow_tests) forbidden: AtomicBool,
    pub(in crate::workflow_tests) forbidden_by_an_ip_allow_list: AtomicBool,
    pub(in crate::workflow_tests) rate_limited_once: AtomicBool,
    pub(in crate::workflow_tests) writes_unreachable: AtomicBool,
    pub(in crate::workflow_tests) before_lookup: Mutex<Option<LookupHook>>,
}

impl FakePulls {
    pub(in crate::workflow_tests) fn open(&self, head: &str, base: &str) -> u64 {
        let mut pulls = self.pulls.lock().unwrap();
        let number = pulls.len() as u64 + 1;
        pulls.push(serde_json::json!({
            "number": number,
            "html_url": format!("https://github.com/{GITHUB_FULL_NAME}/pull/{number}"),
            "state": "open",
            "title": "",
            "body": "",
            "draft": false,
            "head": { "ref": head, "sha": "", "repo": { "id": GITHUB_REPOSITORY_ID } },
            "base": { "ref": base },
            "closed_by": null,
        }));
        number
    }

    pub(in crate::workflow_tests) fn open_from_fork(&self, head: &str, base: &str) -> u64 {
        let number = self.open(head, base);
        self.pulls.lock().unwrap()[number as usize - 1]["head"]["repo"]["id"] =
            (GITHUB_REPOSITORY_ID + 1).into();
        number
    }

    pub(in crate::workflow_tests) fn merge_as(
        &self,
        number: u64,
        login: &str,
        head_oid: &str,
        merge_commit_oid: &str,
    ) {
        self.close_as(number, login);
        let mut pulls = self.pulls.lock().unwrap();
        let pull = &mut pulls[number as usize - 1];
        pull["merged"] = true.into();
        pull["merge_commit_sha"] = merge_commit_oid.into();
        pull["head"]["sha"] = head_oid.into();
    }

    pub(in crate::workflow_tests) fn close_as(&self, number: u64, login: &str) {
        let mut pulls = self.pulls.lock().unwrap();
        let pull = &mut pulls[number as usize - 1];
        pull["state"] = "closed".into();
        pull["closed_by"] = serde_json::json!({ "login": login });
    }

    pub(in crate::workflow_tests) fn rebase_onto(&self, number: u64, base: &str) {
        self.pulls.lock().unwrap()[number as usize - 1]["base"]["ref"] = base.into();
    }

    pub(in crate::workflow_tests) fn reopen(&self, number: u64) {
        let mut pulls = self.pulls.lock().unwrap();
        let pull = &mut pulls[number as usize - 1];
        pull["state"] = "open".into();
        pull["closed_by"] = serde_json::Value::Null;
    }

    pub(in crate::workflow_tests) fn comment_as_app(&self, number: u64, body: &str) {
        self.comments
            .lock()
            .unwrap()
            .push((number, body.to_string()));
    }

    pub(in crate::workflow_tests) fn comment_as(
        &self,
        number: u64,
        login: &str,
        body: &str,
        written_at: &str,
    ) {
        self.bot_comments.lock().unwrap().insert(
            (number, login.to_string()),
            (body.to_string(), written_at.to_string()),
        );
    }

    pub(in crate::workflow_tests) fn react_as(
        &self,
        number: u64,
        login: &str,
        content: &str,
        created_at: &str,
    ) {
        self.reactions
            .lock()
            .unwrap()
            .push((number, reaction(login, content, created_at)));
    }

    pub(in crate::workflow_tests) fn post_comment_as(
        &self,
        number: u64,
        login: &str,
        body: &str,
        written_at: &str,
    ) -> u64 {
        let mut comments = self.person_comments.lock().unwrap();
        let id = PERSON_COMMENT_IDS + comments.len() as u64;
        comments.push((
            number,
            serde_json::json!({
                "id": id,
                "body": body,
                "user": { "login": login },
                "updated_at": written_at,
            }),
        ));
        id
    }

    pub(in crate::workflow_tests) fn react_to_comment_as(
        &self,
        comment_id: u64,
        login: &str,
        content: &str,
        created_at: &str,
    ) {
        self.comment_reactions
            .lock()
            .unwrap()
            .push((comment_id, reaction(login, content, created_at)));
    }

    fn with_reaction_counts(&self, mut comment: serde_json::Value) -> serde_json::Value {
        let reactions = self.comment_reactions.lock().unwrap();
        let count = |content: &str| {
            reactions
                .iter()
                .filter(|(on, reaction)| comment["id"] == *on && reaction["content"] == content)
                .count()
        };
        comment["reactions"] = serde_json::json!({ "+1": count("+1"), "eyes": count("eyes") });
        comment
    }

    pub(in crate::workflow_tests) fn review_as(
        &self,
        number: u64,
        review_id: u64,
        login: &str,
        commit: &str,
    ) {
        self.reviews.lock().unwrap().push((
            number,
            serde_json::json!({ "id": review_id, "user": { "login": login }, "commit_id": commit }),
        ));
    }

    pub(in crate::workflow_tests) fn react_many_as(
        &self,
        number: u64,
        login: &str,
        count: usize,
        created_at: &str,
    ) {
        for _ in 0..count {
            self.react_as(number, login, "eyes", created_at);
        }
    }

    fn listed(
        items: &Mutex<Vec<(u64, serde_json::Value)>>,
        number: u64,
        query: &HashMap<String, String>,
    ) -> axum::response::Response {
        let per_page = query
            .get("per_page")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(30);
        let page = query
            .get("page")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(1);
        let items = items
            .lock()
            .unwrap()
            .iter()
            .filter(|(on, _)| *on == number)
            .map(|(_, item)| item.clone())
            .collect::<Vec<_>>();
        let last = items.len().div_ceil(per_page).max(1);
        let link = format!(
            "<https://api.github.com/repositories/1/items?per_page={per_page}&page={last}>; rel=\"last\""
        );
        let page_items = items
            .into_iter()
            .skip((page - 1) * per_page)
            .take(per_page)
            .collect::<Vec<_>>();
        ([("link", link)], Json(page_items)).into_response()
    }

    pub(in crate::workflow_tests) fn pull(&self, number: u64) -> serde_json::Value {
        self.pulls.lock().unwrap()[number as usize - 1].clone()
    }

    fn refused_write(&self) -> Option<axum::response::Response> {
        if self.writes_unreachable.load(Ordering::SeqCst) {
            return Some(StatusCode::NOT_FOUND.into_response());
        }
        self.refused()
    }

    fn refused(&self) -> Option<axum::response::Response> {
        if self.rate_limited_once.swap(false, Ordering::SeqCst) {
            return Some(
                (
                    StatusCode::FORBIDDEN,
                    [
                        ("x-ratelimit-remaining", "0"),
                        ("x-ratelimit-reset", "4102444800"),
                    ],
                    Json(serde_json::json!({ "message": "API rate limit exceeded" })),
                )
                    .into_response(),
            );
        }
        let message = if self.forbidden.load(Ordering::SeqCst) {
            "Resource not accessible by integration"
        } else if self.forbidden_by_an_ip_allow_list.load(Ordering::SeqCst) {
            "Although you appear to have the correct authorization credentials, the `octo` \
             organization has an IP allow list enabled, and your IP address is not permitted \
             to access this resource."
        } else {
            return None;
        };
        Some(
            (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({ "message": message })),
            )
                .into_response(),
        )
    }
}

impl FakeGitHub {
    fn branch_heads(&self) -> HashMap<String, String> {
        let output = run_git_output(
            Some(&self.repository_path()),
            &[
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                "refs/heads",
            ],
            "list fake GitHub branches",
        )
        .unwrap();
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| {
                let (name, oid) = line.split_once(' ')?;
                Some((
                    name.strip_prefix("refs/heads/")?.to_string(),
                    oid.to_string(),
                ))
            })
            .collect()
    }

    fn with_live_heads(&self, pulls: Vec<serde_json::Value>) -> Vec<serde_json::Value> {
        let heads = self.branch_heads();
        pulls
            .into_iter()
            .map(|mut pull| {
                if pull["state"] == "open" || pull["head"]["sha"] == "" {
                    let recorded = pull["head"]["sha"].as_str().map(str::to_string);
                    pull["head"]["sha"] = heads
                        .get(pull["head"]["ref"].as_str().unwrap())
                        .cloned()
                        .or(recorded)
                        .filter(|sha| !sha.is_empty())
                        .unwrap_or_else(|| "0".repeat(40))
                        .into();
                }
                pull
            })
            .collect()
    }

    fn with_live_head(&self, pull: serde_json::Value) -> serde_json::Value {
        self.with_live_heads(vec![pull]).remove(0)
    }

    fn comparison(&self, base: &str, head: &str) -> Option<&'static str> {
        let repository = self.repository_path();
        let succeeds = |args: &[&str]| {
            run_git_output(Some(&repository), args, "compare fake GitHub commits")
                .unwrap()
                .status
                .success()
        };
        let base = format!("refs/heads/{base}");
        if !succeeds(&["cat-file", "-e", &format!("{head}^{{commit}}")]) {
            return None;
        }
        let behind = succeeds(&["merge-base", "--is-ancestor", head, &base]);
        let ahead = succeeds(&["merge-base", "--is-ancestor", &base, head]);
        match (behind, ahead) {
            (true, true) => Some("identical"),
            (true, false) => Some("behind"),
            (false, true) => Some("ahead"),
            (false, false) => succeeds(&["merge-base", &base, head]).then_some("diverged"),
        }
    }
}

pub(super) fn routes() -> Router<Arc<FakeGitHub>> {
    Router::new()
        .route(
            "/repos/{owner}/{name}/compare/{basehead}",
            get(
                |AxumState(fake): AxumState<Arc<FakeGitHub>>,
                 AxumPath((_, _, basehead)): AxumPath<(String, String, String)>| async move {
                    if let Some(refused) = fake.pulls.refused() {
                        return refused;
                    }
                    let (base, head) = basehead.split_once("...").unwrap();
                    match fake.comparison(base, head) {
                        Some(status) => {
                            Json(serde_json::json!({ "status": status })).into_response()
                        }
                        None => StatusCode::NOT_FOUND.into_response(),
                    }
                },
            ),
        )
        .route(
            "/repos/{owner}/{name}/pulls/{number}/reviews",
            get(
                |AxumState(fake): AxumState<Arc<FakeGitHub>>,
                 AxumPath((_, _, number)): AxumPath<(String, String, u64)>,
                 AxumQuery(query): AxumQuery<HashMap<String, String>>| async move {
                    if let Some(refused) = fake.pulls.refused() {
                        return refused;
                    }
                    FakePulls::listed(&fake.pulls.reviews, number, &query)
                },
            ),
        )
        .route(
            "/repos/{owner}/{name}/issues/{number}/reactions",
            get(
                |AxumState(fake): AxumState<Arc<FakeGitHub>>,
                 AxumPath((_, _, number)): AxumPath<(String, String, u64)>,
                 AxumQuery(query): AxumQuery<HashMap<String, String>>| async move {
                    if let Some(refused) = fake.pulls.refused() {
                        return refused;
                    }
                    FakePulls::listed(&fake.pulls.reactions, number, &query)
                },
            ),
        )
        .route(
            "/repos/{owner}/{name}/issues/comments/{comment_id}/reactions",
            get(
                |AxumState(fake): AxumState<Arc<FakeGitHub>>,
                 AxumPath((_, _, comment_id)): AxumPath<(String, String, u64)>,
                 AxumQuery(query): AxumQuery<HashMap<String, String>>| async move {
                    if let Some(refused) = fake.pulls.refused() {
                        return refused;
                    }
                    FakePulls::listed(&fake.pulls.comment_reactions, comment_id, &query)
                },
            ),
        )
        .route(
            "/repos/{owner}/{name}/pulls",
            get(
                |AxumState(fake): AxumState<Arc<FakeGitHub>>,
                 AxumQuery(query): AxumQuery<HashMap<String, String>>| async move {
                    let hook = fake.pulls.before_lookup.lock().unwrap().take();
                    if let Some(hook) = hook {
                        hook().await;
                    }
                    if let Some(refused) = fake.pulls.refused() {
                        return refused;
                    }
                    let owner = GITHUB_FULL_NAME.split_once('/').unwrap().0;
                    let number = |name: &str, default: usize| {
                        query
                            .get(name)
                            .map_or(default, |value| value.parse().unwrap())
                    };
                    let (page, per_page) = (number("page", 1), number("per_page", 30));
                    let open = fake
                        .pulls
                        .pulls
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|pull| {
                            let head = format!("{owner}:{}", pull["head"]["ref"].as_str().unwrap());
                            pull["state"] == query["state"].as_str()
                                && query.get("head").is_none_or(|wanted| *wanted == head)
                                && query
                                    .get("base")
                                    .is_none_or(|wanted| pull["base"]["ref"] == wanted.as_str())
                        })
                        .skip((page - 1) * per_page)
                        .take(per_page)
                        .cloned()
                        .collect::<Vec<_>>();
                    let open = fake.with_live_heads(open);
                    Json(open).into_response()
                },
            )
            .post(
                |AxumState(fake): AxumState<Arc<FakeGitHub>>,
                 Json(body): Json<serde_json::Value>| async move {
                    if let Some(refused) = fake.pulls.refused_write() {
                        return refused;
                    }
                    let number = fake.pulls.open(
                        body["head"].as_str().unwrap(),
                        body["base"].as_str().unwrap(),
                    );
                    let mut pulls = fake.pulls.pulls.lock().unwrap();
                    let pull = &mut pulls[number as usize - 1];
                    pull["title"] = body["title"].clone();
                    pull["body"] = body["body"].clone();
                    pull["draft"] = body["draft"].clone();
                    let pull = pull.clone();
                    drop(pulls);
                    (StatusCode::CREATED, Json(fake.with_live_head(pull))).into_response()
                },
            ),
        )
        .route(
            "/repos/{owner}/{name}/pulls/{number}",
            get(
                |AxumState(fake): AxumState<Arc<FakeGitHub>>,
                 AxumPath((_, _, number)): AxumPath<(String, String, u64)>| async move {
                    if let Some(refused) = fake.pulls.refused() {
                        return refused;
                    }
                    Json(fake.with_live_head(fake.pulls.pull(number))).into_response()
                },
            )
            .patch(
                |AxumState(fake): AxumState<Arc<FakeGitHub>>,
                 AxumPath((_, _, number)): AxumPath<(String, String, u64)>,
                 Json(body): Json<serde_json::Value>| async move {
                    if let Some(refused) = fake.pulls.refused_write() {
                        return refused;
                    }
                    let mut pulls = fake.pulls.pulls.lock().unwrap();
                    let pull = &mut pulls[number as usize - 1];
                    if let Some(state) = body.get("state") {
                        pull["state"] = state.clone();
                        pull["closed_by"] = serde_json::json!({ "login": APP_LOGIN });
                    }
                    if let Some(base) = body.get("base") {
                        pull["base"]["ref"] = base.clone();
                    }
                    for field in ["title", "body"] {
                        if let Some(value) = body.get(field) {
                            pull[field] = value.clone();
                        }
                    }
                    let pull = pull.clone();
                    drop(pulls);
                    Json(fake.with_live_head(pull)).into_response()
                },
            ),
        )
        .route(
            "/repos/{owner}/{name}/issues/{number}",
            get(
                |AxumState(fake): AxumState<Arc<FakeGitHub>>,
                 AxumPath((_, _, number)): AxumPath<(String, String, u64)>| async move {
                    if let Some(refused) = fake.pulls.refused() {
                        return refused;
                    }
                    let pull = fake.pulls.pull(number);
                    Json(serde_json::json!({
                        "number": number, "state": pull["state"], "closed_by": pull["closed_by"],
                    }))
                    .into_response()
                },
            ),
        )
        .route(
            "/repos/{owner}/{name}/issues/{number}/comments",
            get(
                |AxumState(fake): AxumState<Arc<FakeGitHub>>,
                 AxumPath((_, _, number)): AxumPath<(String, String, u64)>,
                 AxumQuery(query): AxumQuery<HashMap<String, String>>| async move {
                    if let Some(answer) = super::issues::comments_answer(&fake, number, &query) {
                        return answer;
                    }
                    if let Some(refused) = fake.pulls.refused() {
                        return refused;
                    }
                    let comments = if query["page"] == "1" {
                        fake.pulls
                            .comments
                            .lock()
                            .unwrap()
                            .iter()
                            .enumerate()
                            .filter(|(_, (on, _))| *on == number)
                            .map(|(index, (_, body))| {
                                serde_json::json!({
                                    "id": APP_COMMENT_IDS + index as u64,
                                    "body": body,
                                    "user": { "login": APP_LOGIN },
                                })
                            })
                            .chain(
                                fake.pulls
                                    .bot_comments
                                    .lock()
                                    .unwrap()
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, ((on, _), _))| *on == number)
                                    .map(|(index, ((_, login), (body, written_at)))| {
                                        serde_json::json!({
                                            "id": BOT_COMMENT_IDS + index as u64,
                                            "body": body,
                                            "user": { "login": login },
                                            "updated_at": written_at,
                                        })
                                    }),
                            )
                            .chain(
                                fake.pulls
                                    .person_comments
                                    .lock()
                                    .unwrap()
                                    .iter()
                                    .filter(|(on, _)| *on == number)
                                    .map(|(_, comment)| comment.clone()),
                            )
                            .map(|comment| fake.pulls.with_reaction_counts(comment))
                            .collect::<Vec<_>>()
                    } else {
                        Vec::new()
                    };
                    Json(comments).into_response()
                },
            )
            .post(
                |AxumState(fake): AxumState<Arc<FakeGitHub>>,
                 AxumPath((_, _, number)): AxumPath<(String, String, u64)>,
                 Json(body): Json<serde_json::Value>| async move {
                    if let Some(refused) = fake.pulls.refused_write() {
                        return refused;
                    }
                    fake.pulls
                        .comments
                        .lock()
                        .unwrap()
                        .push((number, body["body"].as_str().unwrap().to_string()));
                    (StatusCode::CREATED, Json(serde_json::json!({ "id": 1 }))).into_response()
                },
            ),
        )
}
