use super::*;

mod check_sources;
pub(super) mod issues;
mod pulls;
use crate::github::{GitHubApp, config::GitHubAppConfig};
use axum::{
    Json, Router,
    extract::{FromRequestParts, Path as AxumPath, Query as AxumQuery},
    http::{HeaderMap as AxumHeaderMap, request::Parts},
    response::IntoResponse,
    routing::{get, post},
};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

mod reviews;

pub(super) const INSTALLATION_ID: u64 = 7;
pub(super) const GITHUB_REPOSITORY_ID: u64 = 42;
pub(super) const GITHUB_FULL_NAME: &str = "octo/checks";
pub(super) const WEBHOOK_SECRET: &str = "webhook-secret";
pub(super) const GOOD_CODE: &str = "good-code";
const USER_TOKEN: &str = "github-user-token";

const TEST_GITHUB_APP_KEY: &str = r#"-----BEGIN PRIVATE KEY-----
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC4cQ891SPDKdll
u6REtNymNf7NeHFFFGKzfb9SciQj/946ZwJqoPL1irW9TnGXEKiwlPQP/3eW0ltu
3Cfvxnc/mhYUsciWJ7vZcfJpfDq+eP8QDFE0vS4Z2rndcp9m5iW3gTVqpkoVCD70
/DT2U7A30soOjUBpQbAd+QlkeBITJ8UaBk1mlB1l5dDiT6QjmrSr/1jEph5LbOLR
N4JEWBgRAeF5fowRWhHAa782zjDVQScqW9EonJJkY1PBn9Mmcmtjt5S+gTLAlKhQ
nzYb040N4l3XInl0/KbBz5odHTgTfUguAN3Xll/5cZbnGpTpH2KIhTbpRhrkRY0h
0nUkiC1JAgMBAAECggEAPEyqQPrX0Ex0SLBKCjRfFu/8N8yyq3T4t9nanOe4LRTP
4KQgxB+OjvwkYpmsxUiq/eAU0s4gmOx4/At5+wgVoHON2IIvI/glj/eS2y3EPtVr
/iEow2c+FTHPJjj9KDUCC7ZwckefXLTvcESsRAQkTnvZl1xSvJa/L21lxrUCo8QD
ymnxwh5NBRoIWdxk22mFKdV5EEW43ObmlquDfkcj7F0BQPnc6n713LAzN6y/kD8h
lzY8L2WbZx/yPtUTrvH2qW60wHPVftFsf1aU72Fm31/WsegYJCr+1lIkzLH2agsJ
7dDVN1nxdNT2vE53X6O7gIvfXluCxBI4U0tIqbv66QKBgQDzb2/6nd1LLitMzJ6B
EHzaAQEVn2OXJ9/Be71w4sATsbfRZsuD70jBp0MiZNYnNCYHYeFVQzk1Ew1HiM+V
XcfMCHxPNXOpz86GzC5Ji8fv1UqZuvhKY+U4AJvaxTCdPeJA6Lj6ny6RRNXc6VZi
wDW+ZCiKnHSOZaVKfn/JAOLydwKBgQDB9iBSZqS31+qHq6G3I0oy2ka0cMMyA12t
rnDwBk2Bnj6lHScMks+2qjtTDdpqWWi3kVP+kJteHxcWuhmYtWkOVml8E5iWaQI2
0tsFGsI/8eY9h5e5NSMnVk1+gMcTFHunLH3I+uge0fjCdZFNBJPEu64i3so5IDNJ
9L3xZvQOPwKBgHM5D9uj1Ra8p6oWP//++dmGGClP5Cerq/E8zJIeAaRQvhzTdwjf
vaRLsy8YY3Ty7f0Yizt8Mhu5BNQTIY4lcWhVq+Eh/7kkrzCGfHI7Q0t1vXW+Vb+A
QQKc5yhJpZUHsYvfm46kwbnoxwFlQIpFSCrx5W6WV2T/H5l+/qT5UnJJAoGAGH8S
Q/Xstb9SQoI9sViGpXeF2IIpVOax7R6L6vSQ017+AHJ3HRJpo2NKjMnCHQ5fuFdl
aVAwHyoEC33Df9LhissFFYOQEOcAPZZRzQo9IEBX2MuIMP7yCqTOsrxm6BT9LPbk
h/6QVFwmc8DPcg+y7fTaIFNM7PwRHjUHzDY5epcCgYEA79Ml0vv7k19sDB8A13aH
BZ1CTKR1DddDiEGE3LaFRAJp+wAcZ7z7prc3fxQsQZGOEM6Z3Pjcjnol1bt29rE0
devYjVgcWWz1N5F0wHsGA68ppkppNUQeDKoG05CHMCChPdD8onOqyFdw/mPPgXGi
fAFIvg2Ihs8lJFryn8Z/kFk=
-----END PRIVATE KEY-----"#;

pub(super) type ChangeOnGitHub = Box<dyn FnOnce(&FakeGitHub) + Send>;

#[derive(Default)]
pub(super) struct FakeGitHub {
    pub(super) user_installations: Mutex<Vec<u64>>,
    pub(super) user_repositories: Mutex<Vec<(u64, Value)>>,
    pub(super) installation_repositories: Mutex<Vec<(u64, Value)>>,
    pub(super) installation_states: Mutex<BTreeMap<u64, InstallationState>>,
    pub(super) token_mints: AtomicUsize,
    pub(super) installation_list_reads: AtomicUsize,
    pub(super) failing_user_page: AtomicUsize,
    pub(super) limited_token_answers: Mutex<std::collections::VecDeque<Response>>,
    pub(super) after_limited_token: Mutex<Option<ChangeOnGitHub>>,
    pub(super) check_runs: Mutex<HashMap<String, Vec<Value>>>,
    pub(super) check_run_reads: AtomicUsize,
    pub(super) check_runs_answer_together: Mutex<Option<Arc<tokio::sync::Barrier>>>,
    pub(super) unreadable_commit: Mutex<Option<String>>,
    pub(super) check_runs_limited_until: Mutex<Option<u64>>,
    pub(super) client_clock_unix: Arc<std::sync::atomic::AtomicU64>,
    pull_reviews: Mutex<HashMap<u64, Value>>,
    pub(super) review_threads: Mutex<Value>,
    pub(super) resolution_attempts: Mutex<Vec<String>>,
    pub(super) resolution_error: Mutex<Option<Response>>,
    review_comments: Mutex<HashMap<u64, Value>>,
    collaborator_permissions: Mutex<HashMap<String, Option<(&'static str, u64)>>>,
    pub(super) permission_reads: AtomicUsize,
    pub(super) pulls: pulls::FakePulls,
    pub(super) issues: issues::FakeIssues,
    pub(super) check_run_answers: tokio::sync::RwLock<()>,
    pub(super) check_runs_unavailable: AtomicBool,
    git_root: GitRoot,
}

struct GitRoot(tempfile::TempDir);

impl Default for GitRoot {
    fn default() -> Self {
        Self(tempfile::tempdir().unwrap())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InstallationState {
    Suspended,
    Uninstalled,
}

pub(super) fn github_repository(id: u64, full_name: &str) -> Value {
    json!({ "id": id, "full_name": full_name, "private": true, "owner": {} })
}

pub(super) fn check_run(id: u64, name: &str, commit_oid: &str, conclusion: Option<&str>) -> Value {
    json!({
        "id": id,
        "name": name,
        "head_sha": commit_oid,
        "status": if conclusion.is_some() { "completed" } else { "in_progress" },
        "conclusion": conclusion,
        "details_url": format!("https://github.com/{GITHUB_FULL_NAME}/actions/runs/{id}"),
        "html_url": format!("https://github.com/{GITHUB_FULL_NAME}/runs/{id}"),
    })
}

pub(super) fn user_repository(id: u64, full_name: &str, push: bool) -> Value {
    let mut repository = github_repository(id, full_name);
    repository["permissions"] =
        json!({ "admin": false, "maintain": false, "push": push, "pull": true });
    repository
}

fn covered(repositories: &Mutex<Vec<(u64, Value)>>, installation_id: u64) -> Vec<Value> {
    let repositories = repositories.lock().unwrap();
    let repositories = repositories.iter().filter(|(id, _)| *id == installation_id);
    repositories
        .map(|(_, repository)| repository.clone())
        .collect()
}

struct Hit {
    fake: Arc<FakeGitHub>,
    path: HashMap<String, String>,
    query: HashMap<String, String>,
    headers: AxumHeaderMap,
}

impl FromRequestParts<Arc<FakeGitHub>> for Hit {
    type Rejection = StatusCode;

    async fn from_request_parts(
        parts: &mut Parts,
        fake: &Arc<FakeGitHub>,
    ) -> Result<Self, Self::Rejection> {
        let path = AxumPath::<HashMap<String, String>>::from_request_parts(parts, fake)
            .await
            .map(|AxumPath(path)| path)
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        for (key, value) in &path {
            if matches!(key.as_str(), "id" | "number") && value.parse::<u64>().is_err() {
                return Err(StatusCode::BAD_REQUEST);
            }
        }
        let query = AxumQuery::<HashMap<String, String>>::try_from_uri(&parts.uri)
            .map(|AxumQuery(query)| query)
            .unwrap_or_default();
        Ok(Self {
            fake: Arc::clone(fake),
            path,
            query,
            headers: parts.headers.clone(),
        })
    }
}

impl Hit {
    fn full_name(&self) -> String {
        format!("{}/{}", self.path["owner"], self.path["name"])
    }

    fn id(&self, name: &str) -> u64 {
        self.path[name].parse().unwrap()
    }

    fn bearer(&self) -> &str {
        self.headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .unwrap_or_default()
    }

    fn installation(&self) -> Option<u64> {
        self.bearer()
            .strip_prefix("installation-token-")?
            .parse()
            .ok()
    }

    fn number_or(&self, name: &str, default: usize) -> usize {
        self.query
            .get(name)
            .and_then(|value| value.parse().ok())
            .unwrap_or(default)
    }

    fn listed(&self, repositories: Vec<Value>) -> Json<Value> {
        let total_count = repositories.len();
        let page = paged(
            repositories,
            self.number_or("page", 1),
            self.number_or("per_page", 30),
        );
        Json(json!({ "total_count": total_count, "repositories": page }))
    }

    fn first_page<T>(&self, items: impl FnOnce() -> Vec<T>) -> Vec<T> {
        if self.query["page"] == "1" {
            items()
        } else {
            Vec::new()
        }
    }
}

fn paged<T>(items: impl IntoIterator<Item = T>, page: usize, per_page: usize) -> Vec<T> {
    items
        .into_iter()
        .skip((page - 1) * per_page)
        .take(per_page)
        .collect()
}

fn reply(value: impl serde::Serialize) -> Response {
    Json(value).into_response()
}

fn found(value: Option<Value>) -> Response {
    value.map_or_else(|| StatusCode::NOT_FOUND.into_response(), reply)
}

fn message(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "message": message }))).into_response()
}

pub(super) const PULL_RATE_LIMIT_RESET: u64 = 4_102_444_800;

pub(super) fn rate_limited(status: StatusCode, reset: u64) -> Response {
    let headers = [
        ("x-ratelimit-remaining", "0".to_string()),
        ("x-ratelimit-reset", reset.to_string()),
    ];
    (headers, message(status, "API rate limit exceeded")).into_response()
}

impl FakeGitHub {
    pub(super) async fn install(state: &mut AppState) -> Arc<Self> {
        let fake = Arc::new(Self {
            user_installations: Mutex::new(vec![INSTALLATION_ID]),
            user_repositories: Mutex::new(vec![(
                INSTALLATION_ID,
                user_repository(GITHUB_REPOSITORY_ID, GITHUB_FULL_NAME, true),
            )]),
            installation_repositories: Mutex::new(vec![(
                INSTALLATION_ID,
                github_repository(GITHUB_REPOSITORY_ID, GITHUB_FULL_NAME),
            )]),
            ..Self::default()
        });
        fake.create_repository(GITHUB_FULL_NAME);
        let url = Arc::clone(&fake).serve().await;
        let config = GitHubAppConfig {
            app_id: 123,
            slug: "scope-checks".to_string(),
            private_key: TEST_GITHUB_APP_KEY.to_string(),
            client_id: "Iv1.client".to_string(),
            client_secret: "client-secret".to_string(),
            webhook_secret: WEBHOOK_SECRET.to_string(),
        };
        let git_url = format!("file://{}", fake.git_root.0.path().display());
        let client_clock_unix = fake.client_clock_unix.clone();
        state.github = Some(Arc::new(
            GitHubApp::new(config, &url, &url, &git_url)
                .unwrap()
                .with_rate_limit_clock(Arc::new(move || {
                    match client_clock_unix.load(Ordering::SeqCst) {
                        0 => crate::persistence::unix_now(),
                        set_unix => Ok(set_unix),
                    }
                })),
        ));
        fake
    }

    pub(super) fn repository_path(&self) -> PathBuf {
        self.repository_path_of(GITHUB_FULL_NAME)
    }

    pub(super) fn repository_path_of(&self, full_name: &str) -> PathBuf {
        self.git_root.0.path().join(format!("{full_name}.git"))
    }

    pub(super) fn create_repository(&self, full_name: &str) {
        let repository = self.repository_path_of(full_name);
        fs::create_dir_all(repository.parent().unwrap()).unwrap();
        let args = ["init", "--quiet", "--bare", repository.to_str().unwrap()];
        run_git(None, &args, "create a fake GitHub repository").unwrap();
    }

    pub(super) fn branch_head(&self, branch: &str) -> Option<String> {
        self.branch_head_of(GITHUB_FULL_NAME, branch)
    }

    pub(super) fn branch_head_of(&self, full_name: &str, branch: &str) -> Option<String> {
        let repository = self.repository_path_of(full_name);
        let args = [
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ];
        let output = run_git_output(Some(&repository), &args, "read a fake GitHub branch").unwrap();
        output
            .status
            .success()
            .then(|| String::from_utf8(output.stdout).unwrap().trim().to_string())
    }

    pub(super) fn report_check_runs(&self, commit_oid: &str, runs: Vec<Value>) {
        let mut reported = self.check_runs.lock().unwrap();
        reported.insert(commit_oid.to_string(), runs);
    }

    async fn serve(self: Arc<Self>) -> String {
        let app = Router::new()
            .route("/login/oauth/access_token", post(user_token))
            .route("/user/installations", get(user_installations))
            .route(
                "/user/installations/{id}/repositories",
                get(user_repositories),
            )
            .route("/app/installations/{id}", get(installation))
            .route(
                "/app/installations/{id}/access_tokens",
                post(installation_token),
            )
            .route("/installation/repositories", get(installation_repositories))
            .route(
                "/repos/{owner}/{name}/commits/{sha}/check-runs",
                get(check_runs),
            )
            .merge(reviews::routes())
            .merge(pulls::routes())
            .merge(issues::routes())
            .merge(check_sources::routes())
            .with_state(self);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        url
    }
}

async fn user_token(Json(body): Json<Value>) -> Json<Value> {
    Json(if body["code"] == GOOD_CODE {
        json!({ "access_token": USER_TOKEN, "token_type": "bearer" })
    } else {
        json!({ "error": "bad_verification_code" })
    })
}

async fn user_installations(h: Hit) -> Json<Value> {
    assert_eq!(h.bearer(), USER_TOKEN);
    let installations = h.fake.user_installations.lock().unwrap().clone();
    let ids = installations.iter().map(|id| json!({ "id": id }));
    Json(json!({ "total_count": installations.len(), "installations": ids.collect::<Vec<_>>() }))
}

async fn user_repositories(h: Hit) -> Response {
    assert_eq!(h.bearer(), USER_TOKEN);
    let failing = h.fake.failing_user_page.load(Ordering::SeqCst);
    if failing > 0 && h.number_or("page", 1) == failing {
        return message(StatusCode::BAD_GATEWAY, "Server Error");
    }
    let repositories = covered(&h.fake.user_repositories, h.id("id"));
    h.listed(repositories).into_response()
}

async fn installation(h: Hit) -> Response {
    assert_eq!(h.bearer().split('.').count(), 3);
    let id = h.id("id");
    let suspended_at = match h.fake.installation_states.lock().unwrap().get(&id) {
        Some(InstallationState::Uninstalled) => return StatusCode::NOT_FOUND.into_response(),
        Some(InstallationState::Suspended) => Some("2026-10-01T00:00:00Z"),
        None => None,
    };
    let permissions = json!({
        "actions": "read", "checks": "read", "contents": "write", "issues": "read",
        "metadata": "read", "pull_requests": "write", "workflows": "write",
    });
    reply(json!({ "id": id, "suspended_at": suspended_at, "permissions": permissions }))
}

async fn installation_token(h: Hit, body: axum::body::Bytes) -> Response {
    assert_eq!(h.bearer().split('.').count(), 3);
    let id = h.id("id");
    match h.fake.installation_states.lock().unwrap().get(&id) {
        Some(InstallationState::Uninstalled) => return message(StatusCode::NOT_FOUND, "Not Found"),
        Some(InstallationState::Suspended) => {
            return message(
                StatusCode::FORBIDDEN,
                "This installation has been suspended",
            );
        }
        None => {}
    }
    let mut minted = json!({
        "token": format!("installation-token-{id}"),
        "expires_at": "2099-01-01T00:00:00Z",
    });
    if body.is_empty() {
        h.fake.token_mints.fetch_add(1, Ordering::SeqCst);
        return reply(minted);
    }
    let asked = serde_json::from_slice::<Value>(&body).unwrap();
    let asked = asked["repository_ids"].as_array().unwrap();
    if let Some(answer) = h.fake.limited_token_answers.lock().unwrap().pop_front() {
        return answer;
    }
    let mut repositories = covered(&h.fake.installation_repositories, id);
    repositories.retain(|repository| asked.contains(&repository["id"]));
    if repositories.len() != asked.len() {
        return message(
            StatusCode::UNPROCESSABLE_ENTITY,
            "There is at least one repository that does not exist or is not accessible to the parent installation.",
        );
    }
    minted["token"] = json!("limited-token");
    minted["repositories"] = json!(repositories);
    if let Some(change) = h.fake.after_limited_token.lock().unwrap().take() {
        change(&h.fake);
    }
    reply(minted)
}

async fn installation_repositories(h: Hit) -> Json<Value> {
    h.fake
        .installation_list_reads
        .fetch_add(1, Ordering::SeqCst);
    let id = h.installation().unwrap();
    h.listed(covered(&h.fake.installation_repositories, id))
}

async fn check_runs(h: Hit) -> Response {
    assert_eq!(h.full_name(), GITHUB_FULL_NAME);
    assert_eq!(h.bearer(), format!("installation-token-{INSTALLATION_ID}"));
    assert_eq!(h.query["filter"], "all");
    let runs = h.first_page(|| {
        let runs = h.fake.check_runs.lock().unwrap();
        runs.get(&h.path["sha"]).cloned().unwrap_or_default()
    });
    let together = h.fake.check_runs_answer_together.lock().unwrap().clone();
    h.fake.check_run_reads.fetch_add(1, Ordering::SeqCst);
    let _answer = h.fake.check_run_answers.read().await;
    if h.fake.check_runs_unavailable.load(Ordering::SeqCst) {
        return message(StatusCode::BAD_GATEWAY, "Server Error");
    }
    if let Some(together) = together {
        together.wait().await;
    }
    if let Some(reset) = *h.fake.check_runs_limited_until.lock().unwrap() {
        return rate_limited(StatusCode::FORBIDDEN, reset);
    }
    if h.fake.unreadable_commit.lock().unwrap().as_ref() == Some(&h.path["sha"]) {
        return message(StatusCode::INTERNAL_SERVER_ERROR, "GitHub is down");
    }
    reply(json!({ "total_count": runs.len(), "check_runs": runs }))
}

pub(super) async fn webhook(state: &AppState, event: &str, body: Value, secret: &str) -> Response {
    static DELIVERIES: AtomicUsize = AtomicUsize::new(0);
    let delivery_id = format!("delivery-{}", DELIVERIES.fetch_add(1, Ordering::SeqCst));
    let response = queue_webhook(state, &delivery_id, event, body, secret).await;
    crate::use_cases::github::webhook_deliveries::process_due_github_deliveries(
        state,
        crate::persistence::unix_now,
    )
    .await
    .unwrap();
    response
}

pub(super) async fn queue_webhook(
    state: &AppState,
    delivery_id: &str,
    event: &str,
    body: Value,
    secret: &str,
) -> Response {
    let body = body.to_string();
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(body.as_bytes());
    let signature = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
    router(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/github/webhooks")
                .header("X-GitHub-Event", event)
                .header("X-GitHub-Delivery", delivery_id)
                .header("X-Hub-Signature-256", signature)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap()
}

pub(super) async fn github_state() -> (AppState, Arc<FakeGitHub>) {
    let mut state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let fake = FakeGitHub::install(&mut state).await;
    (state, fake)
}

pub(super) async fn connect_test_repository(
    state: &AppState,
    github_repository_id: u64,
    github_full_name: &str,
    run_import_count: u32,
) {
    let github = (github_repository_id, github_full_name);
    connect_repository(state, TEST_REPO_ID, github, run_import_count).await;
}

pub(super) async fn connect_repository(
    state: &AppState,
    repo_id: &str,
    (github_repository_id, github_full_name): (u64, &str),
    run_import_count: u32,
) {
    state
        .metadata
        .repositories()
        .connect_github_repository(
            scope_domain::github::connection::ConnectGitHubRepository {
                repository_id: repo_id.to_string(),
                installation_id: INSTALLATION_ID,
                github_repository_id,
                github_full_name: github_full_name.to_string(),
                github_private: true,
                acknowledge_public: false,
                sends_nothing: false,
                run_import_count,
                user_id: test_owner_id(),
                now_unix: unix_now(),
            },
            async || Ok::<_, scope_postgres::error::PostgresError>(true),
        )
        .await
        .unwrap();
}

pub(super) async fn deliver_event(
    state: &AppState,
    event: &str,
    action: &str,
    github_repository_id: u64,
    subject: Value,
) {
    let delivery = webhook(
        state,
        event,
        json!({
            "action": action,
            "repository": { "id": github_repository_id, "full_name": GITHUB_FULL_NAME },
            (event): subject,
        }),
        WEBHOOK_SECRET,
    )
    .await;
    assert_eq!(delivery.status(), StatusCode::NO_CONTENT);
}

pub(super) fn github_api(
    state: &AppState,
    method: &str,
    path: &str,
    bearer: &str,
    body: Option<Value>,
) -> Call {
    let uri = format!("/v1/repos/{TEST_REPO_OWNER}/{TEST_REPO_NAME}/github{path}");
    let body = body.map(|body| body.to_string());
    state.request(method, uri, bearer, body.as_deref())
}

pub(super) async fn github_json(state: &AppState, method: &str, path: &str) -> Value {
    github_api(state, method, path, &bearer_header(), None)
        .ok()
        .await
}
