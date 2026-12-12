use super::{
    FakeGitHub, GITHUB_FULL_NAME, GITHUB_REPOSITORY_ID, Hit, found, message, paged, rate_limited,
    reply,
};
use crate::git::command::run_git_output;
use axum::{
    Json, Router,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{MethodRouter, get},
};
use serde_json::{Value, json};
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

fn comment(id: u64, body: &str, login: &str) -> Value {
    json!({ "id": id, "body": body, "user": { "login": login } })
}

type LookupHook = Box<dyn FnOnce() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>;

#[derive(Default)]
pub(crate) struct FakePulls {
    pub(crate) pulls: Mutex<Vec<Value>>,
    pub(crate) comments: Mutex<Vec<(u64, String)>>,
    bot_comments: Mutex<HashMap<(u64, String), String>>,
    reactions: Mutex<Vec<(u64, Value)>>,
    person_comments: Mutex<Vec<(u64, Value)>>,
    comment_reactions: Mutex<Vec<(u64, Value)>>,
    reviews: Mutex<Vec<(u64, Value)>>,
    pub(crate) forbidden: AtomicBool,
    pub(crate) forbidden_by_an_ip_allow_list: AtomicBool,
    pub(crate) rate_limited_once: AtomicBool,
    pub(crate) writes_unreachable: AtomicBool,
    pub(crate) before_lookup: Mutex<Option<LookupHook>>,
}

impl FakePulls {
    pub(crate) fn open(&self, head: &str, base: &str) -> u64 {
        let mut pulls = self.pulls.lock().unwrap();
        let number = pulls.len() as u64 + 1;
        pulls.push(json!({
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

    pub(crate) fn close_as(&self, number: u64, login: &str) {
        self.edit(number, |pull| {
            pull["state"] = "closed".into();
            pull["closed_by"] = json!({ "login": login });
        });
    }

    fn edit(&self, number: u64, change: impl FnOnce(&mut Value)) -> Value {
        let mut pulls = self.pulls.lock().unwrap();
        let pull = &mut pulls[number as usize - 1];
        change(pull);
        pull.clone()
    }

    pub(crate) fn comment_as(&self, number: u64, login: &str, body: &str) {
        let mut comments = self.bot_comments.lock().unwrap();
        comments.insert((number, login.to_string()), body.to_string());
    }

    pub(crate) fn react_as(&self, number: u64, login: &str, content: &str, created_at: &str) {
        let reaction =
            json!({ "user": { "login": login }, "content": content, "created_at": created_at });
        self.reactions.lock().unwrap().push((number, reaction));
    }

    fn with_reaction_counts(&self, mut comment: Value) -> Value {
        let reactions = self.comment_reactions.lock().unwrap();
        let count = |content: &str| {
            reactions
                .iter()
                .filter(|(on, reaction)| comment["id"] == *on && reaction["content"] == content)
                .count()
        };
        comment["reactions"] = json!({ "+1": count("+1"), "eyes": count("eyes") });
        comment
    }

    pub(crate) fn review_as(&self, number: u64, review_id: u64, login: &str, commit: &str) {
        let review = json!({ "id": review_id, "user": { "login": login }, "commit_id": commit });
        self.reviews.lock().unwrap().push((number, review));
    }

    fn listed(items: &Mutex<Vec<(u64, Value)>>, number: u64, h: &Hit) -> Response {
        let (per_page, page) = (h.number_or("per_page", 30), h.number_or("page", 1));
        let items = items.lock().unwrap();
        let items = items.iter().filter(|(on, _)| *on == number);
        let items = items.map(|(_, item)| item.clone()).collect::<Vec<_>>();
        let last = items.len().div_ceil(per_page).max(1);
        let link = format!(
            "<https://api.github.com/repositories/1/items?per_page={per_page}&page={last}>; rel=\"last\""
        );
        ([("link", link)], Json(paged(items, page, per_page))).into_response()
    }

    fn comments_on(&self, number: u64) -> Vec<Value> {
        let comments = self.comments.lock().unwrap();
        let app = comments.iter().enumerate();
        let app = app.filter(|(_, (on, _))| *on == number);
        let app =
            app.map(|(index, (_, body))| comment(APP_COMMENT_IDS + index as u64, body, APP_LOGIN));
        let bot_comments = self.bot_comments.lock().unwrap();
        let bots = bot_comments.iter().enumerate();
        let bots = bots.filter(|(_, ((on, _), _))| *on == number);
        let bots = bots.map(|(index, ((_, login), body))| {
            comment(BOT_COMMENT_IDS + index as u64, body, login)
        });
        let person_comments = self.person_comments.lock().unwrap();
        let people = person_comments.iter().filter(|(on, _)| *on == number);
        let people = people.map(|(_, comment)| comment.clone());
        let all = app.chain(bots).chain(people);
        all.map(|comment| self.with_reaction_counts(comment))
            .collect()
    }

    pub(crate) fn pull(&self, number: u64) -> Value {
        self.pulls.lock().unwrap()[number as usize - 1].clone()
    }

    fn refused_write(&self) -> Option<Response> {
        if self.writes_unreachable.load(Ordering::SeqCst) {
            return Some(StatusCode::NOT_FOUND.into_response());
        }
        self.refused()
    }

    fn refused(&self) -> Option<Response> {
        if self.rate_limited_once.swap(false, Ordering::SeqCst) {
            return Some(rate_limited(4_102_444_800u64, "API rate limit exceeded"));
        }
        let text = if self.forbidden.load(Ordering::SeqCst) {
            "Resource not accessible by integration"
        } else if self.forbidden_by_an_ip_allow_list.load(Ordering::SeqCst) {
            "Although you appear to have the correct authorization credentials, the `octo` \
             organization has an IP allow list enabled, and your IP address is not permitted \
             to access this resource."
        } else {
            return None;
        };
        Some(message(StatusCode::FORBIDDEN, text))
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

    fn apply_live_head(heads: &HashMap<String, String>, mut pull: Value) -> Value {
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
    }

    fn with_live_head(&self, pull: Value) -> Value {
        Self::apply_live_head(&self.branch_heads(), pull)
    }

    fn with_live_heads(&self, pulls: impl IntoIterator<Item = Value>) -> Vec<Value> {
        let heads = self.branch_heads();
        pulls
            .into_iter()
            .map(|pull| Self::apply_live_head(&heads, pull))
            .collect()
    }

    fn comparison(&self, base: &str, head: &str) -> Option<&'static str> {
        let repository = self.repository_path();
        let succeeds = |args: &[&str]| {
            let output = run_git_output(Some(&repository), args, "compare fake GitHub commits");
            output.unwrap().status.success()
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

fn read(answer: fn(&Hit) -> Response) -> MethodRouter<Arc<FakeGitHub>> {
    get(move |h: Hit| async move { h.fake.pulls.refused().unwrap_or_else(|| answer(&h)) })
}

pub(super) fn routes() -> Router<Arc<FakeGitHub>> {
    Router::new()
        .route("/repos/{owner}/{name}/compare/{basehead}", read(compare))
        .route(
            "/repos/{owner}/{name}/pulls/{number}/reviews",
            read(reviews),
        )
        .route(
            "/repos/{owner}/{name}/issues/{number}/reactions",
            read(reactions),
        )
        .route(
            "/repos/{owner}/{name}/issues/comments/{comment_id}/reactions",
            read(comment_reactions),
        )
        .route(
            "/repos/{owner}/{name}/pulls",
            get(list_pulls).post(create_pull),
        )
        .route(
            "/repos/{owner}/{name}/pulls/{number}",
            read(pull).patch(update_pull),
        )
        .route("/repos/{owner}/{name}/issues/{number}", read(issue))
        .route(
            "/repos/{owner}/{name}/issues/{number}/comments",
            get(comments).post(add_comment),
        )
}

fn compare(h: &Hit) -> Response {
    let (base, head) = h.path["basehead"].split_once("...").unwrap();
    found(
        h.fake
            .comparison(base, head)
            .map(|status| json!({ "status": status })),
    )
}

fn reviews(h: &Hit) -> Response {
    FakePulls::listed(&h.fake.pulls.reviews, h.id("number"), h)
}

fn reactions(h: &Hit) -> Response {
    FakePulls::listed(&h.fake.pulls.reactions, h.id("number"), h)
}

fn comment_reactions(h: &Hit) -> Response {
    FakePulls::listed(&h.fake.pulls.comment_reactions, h.id("comment_id"), h)
}

async fn list_pulls(h: Hit) -> Response {
    let hook = h.fake.pulls.before_lookup.lock().unwrap().take();
    if let Some(hook) = hook {
        hook().await;
    }
    if let Some(refused) = h.fake.pulls.refused() {
        return refused;
    }
    let owner = GITHUB_FULL_NAME.split_once('/').unwrap().0;
    let parse_param = |key, default| {
        h.query
            .get(key)
            .map_or(default, |value| value.parse::<usize>().unwrap())
    };
    let (page, per_page) = (parse_param("page", 1), parse_param("per_page", 30));
    let pulls = h.fake.pulls.pulls.lock().unwrap().clone();
    let open = pulls.into_iter().filter(|pull| {
        let head = format!("{owner}:{}", pull["head"]["ref"].as_str().unwrap());
        pull["state"] == h.query["state"].as_str()
            && h.query.get("head").is_none_or(|wanted| *wanted == head)
            && h.query
                .get("base")
                .is_none_or(|wanted| pull["base"]["ref"] == wanted.as_str())
    });
    reply(h.fake.with_live_heads(paged(open, page, per_page)))
}

async fn create_pull(h: Hit, Json(body): Json<Value>) -> Response {
    if let Some(refused) = h.fake.pulls.refused_write() {
        return refused;
    }
    let (head, base) = (
        body["head"].as_str().unwrap(),
        body["base"].as_str().unwrap(),
    );
    let number = h.fake.pulls.open(head, base);
    let pull = h.fake.pulls.edit(number, |pull| {
        for field in ["title", "body", "draft"] {
            pull[field] = body[field].clone();
        }
    });
    (StatusCode::CREATED, Json(h.fake.with_live_head(pull))).into_response()
}

fn pull(h: &Hit) -> Response {
    reply(h.fake.with_live_head(h.fake.pulls.pull(h.id("number"))))
}

async fn update_pull(h: Hit, Json(body): Json<Value>) -> Response {
    if let Some(refused) = h.fake.pulls.refused_write() {
        return refused;
    }
    let pull = h.fake.pulls.edit(h.id("number"), |pull| {
        if let Some(state) = body.get("state") {
            pull["state"] = state.clone();
            pull["closed_by"] = json!({ "login": APP_LOGIN });
        }
        if let Some(base) = body.get("base") {
            pull["base"]["ref"] = base.clone();
        }
        for field in ["title", "body"] {
            if let Some(value) = body.get(field) {
                pull[field] = value.clone();
            }
        }
    });
    reply(h.fake.with_live_head(pull))
}

fn issue(h: &Hit) -> Response {
    let pull = h.fake.pulls.pull(h.id("number"));
    let (state, closed_by) = (&pull["state"], &pull["closed_by"]);
    reply(json!({ "number": h.id("number"), "state": state, "closed_by": closed_by }))
}

async fn comments(h: Hit) -> Response {
    let number = h.id("number");
    if let Some(answer) = super::issues::comments_answer(&h, number) {
        return answer;
    }
    if let Some(refused) = h.fake.pulls.refused() {
        return refused;
    }
    reply(h.first_page(|| h.fake.pulls.comments_on(number)))
}

async fn add_comment(h: Hit, Json(body): Json<Value>) -> Response {
    if let Some(refused) = h.fake.pulls.refused_write() {
        return refused;
    }
    let comment = body["body"].as_str().unwrap().to_string();
    let mut comments = h.fake.pulls.comments.lock().unwrap();
    comments.push((h.id("number"), comment));
    (StatusCode::CREATED, Json(json!({ "id": 1 }))).into_response()
}
