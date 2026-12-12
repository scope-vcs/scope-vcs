use super::*;

pub(super) mod check_sources;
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

#[derive(Default)]
pub(super) struct FakeGitHub {
    pub(super) user_installations: Mutex<Vec<u64>>,
    pub(super) user_repositories: Mutex<Vec<(u64, Value)>>,
    pub(super) installation_repositories: Mutex<Vec<(u64, Value)>>,
    pub(super) installation_states: Mutex<BTreeMap<u64, InstallationState>>,
    pub(super) token_mints: AtomicUsize,
    installation_listings: AtomicUsize,
    pub(super) revoke_at_listing: Mutex<Option<usize>>,
    pub(super) check_runs: Mutex<HashMap<String, Vec<Value>>>,
    pub(super) check_run_reads: AtomicUsize,
    pub(super) check_runs_unavailable: AtomicBool,
    pub(super) check_runs_rate_limited_until: Mutex<Option<u64>>,
    pub(super) client_clock_unix: Arc<std::sync::atomic::AtomicU64>,
    workflow_runs: Mutex<HashMap<String, Vec<Value>>>,
    pub(super) workflow_run_unavailable: AtomicBool,
    workflow_jobs: Mutex<HashMap<u64, Vec<Value>>>,
    pub(super) job_list_reads: AtomicUsize,
    pub(super) job_list_unavailable: AtomicBool,
    job_logs: Mutex<HashMap<u64, Option<String>>>,
    pub(super) job_log_reads: AtomicUsize,
    pub(super) job_log_bytes_served: AtomicUsize,
    pub(super) run_list_reads: AtomicUsize,
    pub(super) run_list_unavailable: AtomicBool,
    pull_reviews: Mutex<HashMap<u64, Value>>,
    review_comments: Mutex<HashMap<u64, Value>>,
    collaborator_permissions: Mutex<HashMap<String, Option<(&'static str, u64)>>>,
    pub(super) permission_reads: AtomicUsize,
    review_threads: Mutex<HashMap<String, Value>>,
    pub(super) pulls: pulls::FakePulls,
    pub(super) check_sources: check_sources::FakeCheckSources,
    pub(super) issues: issues::FakeIssues,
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

fn listed(repositories: &Mutex<Vec<(u64, Value)>>, installation_id: u64) -> Json<Value> {
    let repositories = repositories.lock().unwrap();
    let repositories = repositories.iter().filter(|(id, _)| *id == installation_id);
    let repositories = repositories.map(|(_, repository)| repository.clone());
    let repositories = repositories.collect::<Vec<_>>();
    Json(json!({ "total_count": repositories.len(), "repositories": repositories }))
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
            let valid = match key.as_str() {
                "id" | "number" | "comment_id" => value.parse::<u64>().is_ok(),
                "attempt" => value.parse::<u32>().is_ok(),
                _ => true,
            };
            if !valid {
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

    fn number(&self, name: &str) -> usize {
        self.query[name].parse().unwrap()
    }

    fn number_or(&self, name: &str, default: usize) -> usize {
        self.query
            .get(name)
            .and_then(|value| value.parse().ok())
            .unwrap_or(default)
    }

    fn page<T>(&self, items: impl IntoIterator<Item = T>) -> Vec<T> {
        paged(items, self.number("page"), self.number("per_page"))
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

fn rate_limited(reset: impl ToString, text: &str) -> Response {
    let headers = [
        ("x-ratelimit-remaining", "0".to_string()),
        ("x-ratelimit-reset", reset.to_string()),
    ];
    (headers, message(StatusCode::FORBIDDEN, text)).into_response()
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
        let git_url = fake.git_root.0.path().to_str().unwrap().to_string();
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

    fn repository_workflow_runs(&self, full_name: &str) -> Vec<Value> {
        let runs = self.workflow_runs.lock().unwrap();
        runs.get(full_name).cloned().unwrap_or_default()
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
            .route("/repos/{owner}/{name}/actions/runs", get(workflow_runs))
            .route("/repos/{owner}/{name}/actions/runs/{id}", get(workflow_run))
            .route(
                "/repos/{owner}/{name}/actions/runs/{id}/attempts/{attempt}/jobs",
                get(jobs),
            )
            .route("/repos/{owner}/{name}/actions/jobs/{id}", get(job))
            .route(
                "/repos/{owner}/{name}/actions/jobs/{id}/logs",
                get(job_log_location),
            )
            .route("/job-logs/{id}", get(job_log))
            .merge(reviews::routes())
            .merge(pulls::routes())
            .merge(check_sources::routes())
            .merge(issues::routes())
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

async fn user_repositories(h: Hit) -> Json<Value> {
    assert_eq!(h.bearer(), USER_TOKEN);
    listed(&h.fake.user_repositories, h.id("id"))
}

async fn installation(h: Hit) -> Response {
    assert_eq!(h.bearer().split('.').count(), 3);
    let id = h.id("id");
    let suspended_at = match h.fake.installation_states.lock().unwrap().get(&id) {
        Some(InstallationState::Uninstalled) => return StatusCode::NOT_FOUND.into_response(),
        Some(InstallationState::Suspended) => Some("2026-10-01T00:00:00Z"),
        None => None,
    };
    let permissions = h.fake.check_sources.permissions.lock().unwrap().clone();
    reply(json!({ "id": id, "suspended_at": suspended_at, "permissions": permissions }))
}

async fn installation_token(h: Hit) -> Json<Value> {
    assert_eq!(h.bearer().split('.').count(), 3);
    h.fake.token_mints.fetch_add(1, Ordering::SeqCst);
    Json(json!({
        "token": format!("installation-token-{}", h.id("id")),
        "expires_at": "2099-01-01T00:00:00Z",
    }))
}

async fn installation_repositories(h: Hit) -> Json<Value> {
    let installation_id = h.installation().unwrap();
    let listing = h.fake.installation_listings.fetch_add(1, Ordering::SeqCst) + 1;
    if *h.fake.revoke_at_listing.lock().unwrap() == Some(listing) {
        h.fake.installation_repositories.lock().unwrap().clear();
    }
    listed(&h.fake.installation_repositories, installation_id)
}

async fn check_runs(h: Hit) -> Response {
    assert_eq!(h.full_name(), GITHUB_FULL_NAME);
    assert_eq!(h.bearer(), format!("installation-token-{INSTALLATION_ID}"));
    assert_eq!(h.query["filter"], "all");
    h.fake.check_run_reads.fetch_add(1, Ordering::SeqCst);
    if h.fake.check_runs_unavailable.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if let Some(reset) = *h.fake.check_runs_rate_limited_until.lock().unwrap() {
        return rate_limited(reset, "API rate limit exceeded for installation ID 7.");
    }
    let runs = h.first_page(|| {
        let runs = h.fake.check_runs.lock().unwrap();
        runs.get(&h.path["sha"]).cloned().unwrap_or_default()
    });
    reply(json!({ "total_count": runs.len(), "check_runs": runs }))
}

async fn workflow_runs(h: Hit) -> Response {
    let runs = h.fake.repository_workflow_runs(&h.full_name());
    let (page, per_page) = (h.number("page"), h.number("per_page"));
    let runs = if h.query.contains_key("branch") {
        let (branch, head_sha) = (h.query["branch"].as_str(), h.query["head_sha"].as_str());
        let matching = |run: &Value| run["head_branch"] == branch && run["head_sha"] == head_sha;
        runs.into_iter()
            .filter(|run| page == 1 && matching(run))
            .collect::<Vec<_>>()
    } else {
        h.fake.run_list_reads.fetch_add(1, Ordering::SeqCst);
        if h.fake.run_list_unavailable.load(Ordering::SeqCst) {
            return message(StatusCode::BAD_GATEWAY, "Server Error");
        }
        let mut runs = runs;
        runs.sort_by_key(|run| std::cmp::Reverse(run["id"].as_u64()));
        paged(runs, page, per_page)
    };
    reply(json!({ "total_count": runs.len(), "workflow_runs": runs }))
}

async fn workflow_run(h: Hit) -> Response {
    if h.fake.workflow_run_unavailable.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let runs = h.fake.repository_workflow_runs(&h.full_name());
    found(runs.into_iter().find(|run| run["id"] == h.id("id")))
}

async fn jobs(h: Hit) -> Response {
    h.fake.job_list_reads.fetch_add(1, Ordering::SeqCst);
    if h.fake.job_list_unavailable.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let jobs = h.first_page(|| {
        let jobs = h.fake.workflow_jobs.lock().unwrap();
        jobs.get(&h.id("id")).cloned().unwrap_or_default()
    });
    reply(json!({ "total_count": jobs.len(), "jobs": jobs }))
}

async fn job(h: Hit) -> Response {
    let jobs = h.fake.workflow_jobs.lock().unwrap();
    found(
        jobs.values()
            .flatten()
            .find(|job| job["id"] == h.id("id"))
            .cloned(),
    )
}

async fn job_log_location(h: Hit) -> impl IntoResponse {
    let location = format!("/job-logs/{}", h.id("id"));
    (
        StatusCode::FOUND,
        [(axum::http::header::LOCATION, location)],
    )
}

async fn job_log(h: Hit) -> Response {
    h.fake.job_log_reads.fetch_add(1, Ordering::SeqCst);
    let range = h
        .headers
        .get(axum::http::header::RANGE)
        .and_then(|range| range.to_str().ok())
        .and_then(|range| range.strip_prefix("bytes="))
        .and_then(|range| range.split_once('-'))
        .map(|(start, end)| (start.parse::<usize>().unwrap(), end.parse().ok()));
    let bytes = match h.fake.job_logs.lock().unwrap().get(&h.id("id")).cloned() {
        Some(Some(log)) => log.into_bytes(),
        Some(None) => return StatusCode::GONE.into_response(),
        None => return StatusCode::NOT_FOUND.into_response(),
    };
    let served = &h.fake.job_log_bytes_served;
    let Some((start, end)) = range else {
        served.fetch_add(bytes.len(), Ordering::SeqCst);
        return bytes.into_response();
    };
    if start >= bytes.len() {
        return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    }
    let last = end.unwrap_or(bytes.len() - 1).min(bytes.len() - 1);
    let part = bytes[start..=last].to_vec();
    served.fetch_add(part.len(), Ordering::SeqCst);
    let content_range = format!("bytes {start}-{last}/{}", bytes.len());
    let headers = [(axum::http::header::CONTENT_RANGE, content_range)];
    (StatusCode::PARTIAL_CONTENT, headers, part).into_response()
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
    state
        .metadata
        .repositories()
        .connect_github_repository(
            scope_domain::github::connection::ConnectGitHubRepository {
                repository_id: TEST_REPO_ID.to_string(),
                installation_id: INSTALLATION_ID,
                github_repository_id,
                github_full_name: github_full_name.to_string(),
                github_private: true,
                acknowledge_public: false,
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
