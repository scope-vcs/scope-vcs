use scope_domain::github::check_catalog::{
    GITHUB_JOB_CONDITION_MESSAGE, GITHUB_MAIN_PULL_REQUESTS_MESSAGE, GITHUB_PATH_FILTER_MESSAGE,
    GITHUB_PULL_REQUEST_OPENED_ONLY_MESSAGE, GITHUB_PULL_REQUEST_PUSHES_ONLY_MESSAGE,
    GITHUB_STACKED_PULL_REQUESTS_MESSAGE, GitHubCatalogCheck, GitHubCheckCatalog, GitHubCheckRuns,
    GitHubCheckSources, GitHubWorkflowFile, GitHubWorkflowSummary, WorkflowUnread, WorkflowValue,
    github_check_catalog,
};
use serde::Deserialize;
use serde::de::{DeserializeOwned, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use std::fmt;

struct Json(WorkflowValue);

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(JsonVisitor).map(Json)
    }
}

struct JsonVisitor;

impl<'de> Visitor<'de> for JsonVisitor {
    type Value = WorkflowValue;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a workflow value")
    }

    fn visit_unit<E>(self) -> Result<WorkflowValue, E> {
        Ok(WorkflowValue::Null)
    }

    fn visit_bool<E>(self, value: bool) -> Result<WorkflowValue, E> {
        Ok(WorkflowValue::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<WorkflowValue, E> {
        Ok(WorkflowValue::Integer(value))
    }

    fn visit_u64<E: Error>(self, value: u64) -> Result<WorkflowValue, E> {
        i64::try_from(value)
            .map(WorkflowValue::Integer)
            .map_err(E::custom)
    }

    fn visit_f64<E>(self, value: f64) -> Result<WorkflowValue, E> {
        Ok(WorkflowValue::Real(value))
    }

    fn visit_str<E>(self, value: &str) -> Result<WorkflowValue, E> {
        Ok(WorkflowValue::String(value.to_string()))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<WorkflowValue, A::Error> {
        let mut items = Vec::new();
        while let Some(Json(item)) = seq.next_element()? {
            items.push(item);
        }
        Ok(WorkflowValue::Sequence(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<WorkflowValue, A::Error> {
        let mut entries = Vec::new();
        while let Some((key, Json(value))) = map.next_entry()? {
            entries.push((key, value));
        }
        Ok(WorkflowValue::Mapping(entries))
    }
}

fn parse<T: DeserializeOwned>(text: &str) -> T {
    serde_json::from_str(text).unwrap()
}

fn mapping(entries: Vec<(&str, WorkflowValue)>) -> WorkflowValue {
    WorkflowValue::Mapping(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

fn workflow(path: &str, on: WorkflowValue, jobs: WorkflowValue) -> GitHubWorkflowFile {
    GitHubWorkflowFile {
        path: path.to_string(),
        document: Ok(mapping(vec![("on", on), ("jobs", jobs)])),
    }
}

const CI: &str = ".github/workflows/ci.yml";

fn step_job() -> WorkflowValue {
    parse::<Json>(r#"{"runs-on": "ubuntu-latest"}"#).0
}

fn sources(files: Vec<GitHubWorkflowFile>) -> GitHubCheckSources {
    GitHubCheckSources {
        workflow_files_left_out: false,
        workflow_files: files,
        workflow_states: Vec::new(),
        required_on_github: Vec::new(),
        reported_on_main: Vec::new(),
        opens_pull_requests: false,
    }
}

fn maybe(reason: &str) -> GitHubCheckRuns {
    GitHubCheckRuns::Maybe(reason.to_string())
}

fn check(name: &str, runs: GitHubCheckRuns) -> GitHubCatalogCheck {
    GitHubCatalogCheck {
        name: name.to_string(),
        workflow_path: Some(CI.to_string()),
        runs: Some(runs),
        required_on_github: false,
        reported_on_main: false,
    }
}

fn job_names(
    job: WorkflowValue,
    extra_files: Vec<GitHubWorkflowFile>,
) -> (Vec<String>, Vec<String>) {
    let on = parse::<Json>(r#"{"push": {"branches": ["scope/**"]}}"#).0;
    let mut files = vec![workflow(CI, on, mapping(vec![("build", job)]))];
    files.extend(extra_files);
    let catalog = github_check_catalog(sources(files));
    let ci = catalog
        .workflows
        .iter()
        .find(|summary| summary.path == CI)
        .unwrap();
    (
        catalog
            .checks
            .iter()
            .filter(|check| check.workflow_path.as_deref() == Some(CI))
            .map(|check| check.name.clone())
            .collect(),
        ci.runtime_named_jobs.clone(),
    )
}

#[test]
fn this_repository_runs_on_request_branches_and_flags_conditional_jobs() {
    let document = parse::<Json>(
        r#"{
            "name": "CI",
            "on": {"pull_request": null, "push": {"branches": ["scope/**"]}},
            "jobs": {
                "plan": {"runs-on": "ubuntu-latest"},
                "release": {"name": "Release", "if": "github.ref == 'refs/heads/main'"}
            }
        }"#,
    );
    let file = GitHubWorkflowFile {
        path: CI.to_string(),
        document: Ok(document.0),
    };
    assert_eq!(
        github_check_catalog(sources(vec![file])),
        GitHubCheckCatalog {
            incomplete: false,
            workflows: vec![GitHubWorkflowSummary {
                path: CI.to_string(),
                name: "CI".to_string(),
                runs: GitHubCheckRuns::Yes,
                triggers: vec!["pull_request".to_string(), "push".to_string()],
                runtime_named_jobs: Vec::new(),
            }],
            checks: vec![
                check("Release", maybe(GITHUB_JOB_CONDITION_MESSAGE)),
                check("plan", GitHubCheckRuns::Yes),
            ],
        }
    );
}

const TRIGGER_CASES: &str = r#"[
    ["bare push", "push", false, "yes"],
    ["event list", ["pull_request", "push"], false, "yes"],
    ["null push", {"push": null}, false, "yes"],
    ["single segment glob", {"push": {"branches": ["scope/*"]}}, false, "no"],
    ["branch string", {"push": {"branches": "scope/**"}}, false, "yes"],
    ["later negation excludes",
        {"push": {"branches": ["scope/**", "!scope/requests/*"]}}, false, "no"],
    ["ignored branches", {"push": {"branches-ignore": ["scope/**"]}}, false, "no"],
    ["other ignored branches", {"push": {"branches-ignore": ["main"]}}, false, "yes"],
    ["tags only", {"push": {"tags": ["v*"]}}, false, "no"],
    ["tags with branches", {"push": {"tags": ["v*"], "branches": ["**"]}}, false, "yes"],
    ["push paths", {"push": {"branches": ["scope/**"], "paths": ["web/**"]}}, false, "paths"],
    ["pull request without Scope pull requests", {"pull_request": null}, false, "no"],
    ["pull request with Scope pull requests", {"pull_request": null}, true, "yes"],
    ["pull request into another base",
        {"pull_request": {"branches": ["release/**"]}}, true, "no"],
    ["pull request into main only", {"pull_request": {"branches": ["main"]}}, true, "main"],
    ["pull request into request branches only",
        {"pull_request": {"branches": ["scope/**"]}}, true, "stacked"],
    ["pull request into main and request branches",
        {"pull_request": {"branches": ["main", "scope/**"]}}, true, "yes"],
    ["pull request closed only",
        {"pull_request": {"types": ["closed", "labeled"]}}, true, "no"],
    ["pull request opened only", {"pull_request": {"types": ["opened"]}}, true, "opened"],
    ["pull request synchronize only",
        {"pull_request": {"types": ["labeled", "synchronize"]}}, true, "pushes"],
    ["pull request opened and synchronize",
        {"pull_request": {"types": ["opened", "synchronize"]}}, true, "yes"],
    ["pull request paths", {"pull_request": {"paths-ignore": ["docs/**"]}}, true, "paths"],
    ["unfiltered event wins over path filter",
        {"push": {"paths": ["web/**"]}, "pull_request": null}, true, "yes"],
    ["pull request target", {"pull_request_target": null}, true, "no"],
    ["manual only", "workflow_dispatch", true, "no"]
]"#;

#[test]
fn workflow_triggers_decide_whether_request_branches_run() {
    let cases: Vec<(String, Json, bool, String)> = parse(TRIGGER_CASES);
    for (label, Json(on), opens_pull_requests, expected) in cases {
        let jobs = mapping(vec![("build", step_job())]);
        let mut sources = sources(vec![workflow(CI, on, jobs)]);
        sources.opens_pull_requests = opens_pull_requests;
        let catalog = github_check_catalog(sources);
        let runs = &catalog.workflows[0].runs;
        let expected = match expected.as_str() {
            "yes" => GitHubCheckRuns::Yes,
            "paths" => maybe(GITHUB_PATH_FILTER_MESSAGE),
            "main" => maybe(GITHUB_MAIN_PULL_REQUESTS_MESSAGE),
            "stacked" => maybe(GITHUB_STACKED_PULL_REQUESTS_MESSAGE),
            "opened" => maybe(GITHUB_PULL_REQUEST_OPENED_ONLY_MESSAGE),
            "pushes" => maybe(GITHUB_PULL_REQUEST_PUSHES_ONLY_MESSAGE),
            "no" => {
                assert!(
                    matches!(runs, GitHubCheckRuns::No(message) if message.contains("scope/**")),
                    "{label}: {runs:?}"
                );
                runs.clone()
            }
            other => panic!("unknown expectation {other}"),
        };
        assert_eq!(runs, &expected, "{label}");
        assert_eq!(catalog.checks[0].runs.as_ref(), Some(runs), "{label}");
    }
}

const JOB_CASES: &str = r#"[
    ["plain", {"runs-on": "ubuntu-latest"}, ["build"], []],
    ["named", {"name": "Build"}, ["Build"], []],
    ["matrix suffix",
        {"strategy": {"matrix": {"os": ["linux", "mac"], "python": [3.1, 3]}}, "name": "Test"},
        ["Test (linux, 3)", "Test (linux, 3.1)", "Test (mac, 3)", "Test (mac, 3.1)"], []],
    ["matrix exclude",
        {"strategy": {"matrix": {"os": ["linux", "mac"], "python": [3.1, 3],
            "exclude": [{"os": "mac", "python": 3}]}}},
        ["build (linux, 3)", "build (linux, 3.1)", "build (mac, 3.1)"], []],
    ["include only",
        {"strategy": {"matrix": {"include": [
            {"os": "linux", "shard": 1}, {"os": "mac", "debug": true}]}}},
        ["build (linux, 1)", "build (mac, true)"], []],
    ["matrix substituted name",
        {"strategy": {"matrix": {"os": ["linux", "mac"], "python": [3.1, 3]}},
            "name": "Test on ${{ matrix.os }}/${{matrix.python}}"},
        ["Test on linux/3", "Test on linux/3.1", "Test on mac/3", "Test on mac/3.1"], []],
    ["include with dimensions",
        {"strategy": {"matrix": {"os": ["linux", "mac"], "python": [3.1, 3],
            "include": [{"os": "windows"}]}}},
        [], ["build"]],
    ["matrix from JSON",
        {"strategy": {"matrix": "${{ fromJSON(needs.plan.outputs.matrix) }}"}}, [], ["build"]],
    ["expression matrix value",
        {"strategy": {"matrix": {"os": ["linux", "${{ vars.RUNNER }}"]}}}, [], ["build"]],
    ["expression include value",
        {"strategy": {"matrix": {"include": [{"os": "${{ vars.RUNNER }}"}]}},
            "name": "Test on ${{ matrix.os }}"},
        [], ["build"]],
    ["non scalar matrix value",
        {"strategy": {"matrix": {"os": [{"name": "linux"}]}}}, [], ["build"]],
    ["context in name", {"name": "Deploy ${{ github.ref_name }}"}, [], ["build"]],
    ["unknown matrix key in name",
        {"strategy": {"matrix": {"os": ["linux", "mac"], "python": [3.1, 3]}},
            "name": "Test ${{ matrix.arch }}"},
        [], ["build"]]
]"#;

#[test]
fn job_check_names_expand_matrices_or_defer_to_runtime() {
    let values = (0..10).map(|value| value.to_string()).collect::<Vec<_>>();
    let axes = (0..10)
        .map(|axis| (format!("axis{axis}"), serde_json::json!(values)))
        .collect::<serde_json::Map<_, _>>();
    let huge = serde_json::json!({ "strategy": { "matrix": axes } }).to_string();
    let mut cases: Vec<(String, Json, Vec<String>, Vec<String>)> = parse(JOB_CASES);
    cases.push((
        "matrix larger than GitHub allows".to_string(),
        parse(&huge),
        Vec::new(),
        vec!["build".to_string()],
    ));
    for (label, Json(job), expected_names, expected_runtime) in cases {
        let (names, runtime) = job_names(job, Vec::new());
        assert_eq!(names, expected_names, "{label}");
        assert_eq!(runtime, expected_runtime, "{label}");
    }
}

#[test]
fn reusable_calls_stop_past_the_depth_limit() {
    let uses = |level: usize| {
        mapping(vec![(
            "uses",
            WorkflowValue::String(format!("./.github/workflows/l{level}.yml")),
        )])
    };
    let chain = (1..=6)
        .map(|level| {
            let jobs = if level == 6 {
                mapping(vec![("leaf", step_job())])
            } else {
                mapping(vec![("next", uses(level + 1))])
            };
            let on = mapping(vec![("workflow_call", WorkflowValue::Null)]);
            workflow(&format!(".github/workflows/l{level}.yml"), on, jobs)
        })
        .collect::<Vec<_>>();
    let (shallow, shallow_runtime) = job_names(uses(3), chain.clone());
    assert_eq!(shallow, ["build / next / next / next / leaf"]);
    assert!(shallow_runtime.is_empty());

    let (deep, deep_runtime) = job_names(uses(1), chain);
    assert!(deep.is_empty());
    assert_eq!(deep_runtime, ["build"]);
}

#[test]
fn a_list_missing_any_workflow_is_marked_incomplete() {
    let listed = || workflow(CI, WorkflowValue::String("push".to_string()), step_job());
    let mut long_name = listed();
    long_name.document = Ok(mapping(vec![
        ("name", WorkflowValue::String("n".repeat(2 * 1024 * 1024))),
        ("on", WorkflowValue::String("push".to_string())),
    ]));
    let mut unread = listed();
    unread.document = Err(WorkflowUnread::ByScope("too large".to_string()));
    for (file, incomplete) in [(listed(), false), (long_name, true), (unread, true)] {
        let catalog = github_check_catalog(sources(vec![file]));
        assert_eq!(catalog.incomplete, incomplete);
    }
}
