use scope_domain::github::check_catalog::{
    GITHUB_JOB_CONDITION_MESSAGE, GITHUB_MAIN_PULL_REQUESTS_MESSAGE, GITHUB_PATH_FILTER_MESSAGE,
    GITHUB_PULL_REQUEST_OPENED_ONLY_MESSAGE, GITHUB_PULL_REQUEST_PUSHES_ONLY_MESSAGE,
    GITHUB_STACKED_PULL_REQUESTS_MESSAGE, GitHubCatalogCheck, GitHubCheckCatalog, GitHubCheckRuns,
    GitHubCheckSources, GitHubWorkflowFile, GitHubWorkflowSummary, WorkflowValue,
    github_check_catalog,
};

fn s(value: &str) -> WorkflowValue {
    WorkflowValue::String(value.to_string())
}

fn seq(items: &[WorkflowValue]) -> WorkflowValue {
    WorkflowValue::Sequence(items.to_vec())
}

fn strs(items: &[&str]) -> WorkflowValue {
    WorkflowValue::Sequence(items.iter().map(|item| s(item)).collect())
}

fn map(entries: &[(&str, WorkflowValue)]) -> WorkflowValue {
    WorkflowValue::Mapping(
        entries
            .iter()
            .map(|(key, value)| ((*key).to_string(), value.clone()))
            .collect(),
    )
}

fn file(path: &str, document: WorkflowValue) -> GitHubWorkflowFile {
    GitHubWorkflowFile {
        path: path.to_string(),
        document: Ok(document),
    }
}

fn workflow(on: WorkflowValue, jobs: WorkflowValue) -> WorkflowValue {
    map(&[("on", on), ("jobs", jobs)])
}

fn step_job() -> WorkflowValue {
    map(&[("runs-on", s("ubuntu-latest"))])
}

fn scope_push() -> WorkflowValue {
    map(&[("push", map(&[("branches", strs(&["scope/**"]))]))])
}

fn sources(files: Vec<GitHubWorkflowFile>) -> GitHubCheckSources {
    GitHubCheckSources {
        workflow_files: files,
        workflow_states: Vec::new(),
        required_on_github: Vec::new(),
        reported_on_main: Vec::new(),
        opens_pull_requests: false,
    }
}

fn yes() -> GitHubCheckRuns {
    GitHubCheckRuns::Yes
}

fn maybe(reason: &str) -> GitHubCheckRuns {
    GitHubCheckRuns::Maybe(reason.to_string())
}

fn check(name: &str, path: &str, runs: GitHubCheckRuns) -> GitHubCatalogCheck {
    GitHubCatalogCheck {
        name: name.to_string(),
        workflow_path: Some(path.to_string()),
        runs: Some(runs),
        required_on_github: false,
        reported_on_main: false,
    }
}

fn job_names(
    job: WorkflowValue,
    extra_files: Vec<GitHubWorkflowFile>,
) -> (Vec<String>, Vec<String>) {
    let mut files = vec![file(
        ".github/workflows/ci.yml",
        workflow(scope_push(), map(&[("build", job)])),
    )];
    files.extend(extra_files);
    let catalog = github_check_catalog(sources(files));
    let ci = catalog
        .workflows
        .iter()
        .find(|summary| summary.path == ".github/workflows/ci.yml")
        .unwrap();
    (
        catalog
            .checks
            .iter()
            .filter(|check| check.workflow_path.as_deref() == Some(ci.path.as_str()))
            .map(|check| check.name.clone())
            .collect(),
        ci.runtime_named_jobs.clone(),
    )
}

#[test]
fn this_repository_runs_on_request_branches_and_flags_conditional_jobs() {
    let document = map(&[
        ("name", s("CI")),
        (
            "on",
            map(&[
                ("pull_request", WorkflowValue::Null),
                ("push", map(&[("branches", strs(&["scope/**"]))])),
            ]),
        ),
        (
            "jobs",
            map(&[
                ("plan", step_job()),
                (
                    "release",
                    map(&[
                        ("name", s("Release")),
                        ("if", s("github.ref == 'refs/heads/main'")),
                    ]),
                ),
            ]),
        ),
    ]);
    let catalog = github_check_catalog(sources(vec![file(".github/workflows/ci.yml", document)]));

    assert_eq!(
        catalog,
        GitHubCheckCatalog {
            workflows: vec![GitHubWorkflowSummary {
                path: ".github/workflows/ci.yml".to_string(),
                name: "CI".to_string(),
                runs: yes(),
                triggers: vec!["pull_request".to_string(), "push".to_string()],
                runtime_named_jobs: Vec::new(),
            }],
            checks: vec![
                check(
                    "Release",
                    ".github/workflows/ci.yml",
                    maybe(GITHUB_JOB_CONDITION_MESSAGE)
                ),
                check("plan", ".github/workflows/ci.yml", yes()),
            ],
        }
    );
}

#[test]
fn workflow_triggers_decide_whether_request_branches_run() {
    let push = |config: WorkflowValue| map(&[("push", config)]);
    let pull_request = |config: WorkflowValue| map(&[("pull_request", config)]);
    let cases = [
        ("bare push", s("push"), false, Some(yes())),
        (
            "event list",
            strs(&["pull_request", "push"]),
            false,
            Some(yes()),
        ),
        ("null push", push(WorkflowValue::Null), false, Some(yes())),
        (
            "single segment glob",
            push(map(&[("branches", strs(&["scope/*"]))])),
            false,
            None,
        ),
        (
            "branch string",
            push(map(&[("branches", s("scope/**"))])),
            false,
            Some(yes()),
        ),
        (
            "later negation excludes",
            push(map(&[(
                "branches",
                strs(&["scope/**", "!scope/requests/*"]),
            )])),
            false,
            None,
        ),
        (
            "ignored branches",
            push(map(&[("branches-ignore", strs(&["scope/**"]))])),
            false,
            None,
        ),
        (
            "other ignored branches",
            push(map(&[("branches-ignore", strs(&["main"]))])),
            false,
            Some(yes()),
        ),
        (
            "tags only",
            push(map(&[("tags", strs(&["v*"]))])),
            false,
            None,
        ),
        (
            "tags with branches",
            push(map(&[("tags", strs(&["v*"])), ("branches", strs(&["**"]))])),
            false,
            Some(yes()),
        ),
        (
            "push paths",
            push(map(&[
                ("branches", strs(&["scope/**"])),
                ("paths", strs(&["web/**"])),
            ])),
            false,
            Some(maybe(GITHUB_PATH_FILTER_MESSAGE)),
        ),
        (
            "pull request without Scope pull requests",
            pull_request(WorkflowValue::Null),
            false,
            None,
        ),
        (
            "pull request with Scope pull requests",
            pull_request(WorkflowValue::Null),
            true,
            Some(yes()),
        ),
        (
            "pull request into another base",
            pull_request(map(&[("branches", strs(&["release/**"]))])),
            true,
            None,
        ),
        (
            "pull request into main only",
            pull_request(map(&[("branches", strs(&["main"]))])),
            true,
            Some(maybe(GITHUB_MAIN_PULL_REQUESTS_MESSAGE)),
        ),
        (
            "pull request into request branches only",
            pull_request(map(&[("branches", strs(&["scope/**"]))])),
            true,
            Some(maybe(GITHUB_STACKED_PULL_REQUESTS_MESSAGE)),
        ),
        (
            "pull request into main and request branches",
            pull_request(map(&[("branches", strs(&["main", "scope/**"]))])),
            true,
            Some(yes()),
        ),
        (
            "pull request closed only",
            pull_request(map(&[("types", strs(&["closed", "labeled"]))])),
            true,
            None,
        ),
        (
            "pull request opened only",
            pull_request(map(&[("types", strs(&["opened"]))])),
            true,
            Some(maybe(GITHUB_PULL_REQUEST_OPENED_ONLY_MESSAGE)),
        ),
        (
            "pull request synchronize only",
            pull_request(map(&[("types", strs(&["labeled", "synchronize"]))])),
            true,
            Some(maybe(GITHUB_PULL_REQUEST_PUSHES_ONLY_MESSAGE)),
        ),
        (
            "pull request opened and synchronize",
            pull_request(map(&[("types", strs(&["opened", "synchronize"]))])),
            true,
            Some(yes()),
        ),
        (
            "pull request paths",
            pull_request(map(&[("paths-ignore", strs(&["docs/**"]))])),
            true,
            Some(maybe(GITHUB_PATH_FILTER_MESSAGE)),
        ),
        (
            "unfiltered event wins over path filter",
            map(&[
                ("push", map(&[("paths", strs(&["web/**"]))])),
                ("pull_request", WorkflowValue::Null),
            ]),
            true,
            Some(yes()),
        ),
        (
            "pull request target",
            map(&[("pull_request_target", WorkflowValue::Null)]),
            true,
            None,
        ),
        ("manual only", s("workflow_dispatch"), true, None),
    ];
    for (label, on, opens_pull_requests, expected) in cases {
        let mut sources = sources(vec![file(
            ".github/workflows/ci.yml",
            workflow(on, map(&[("build", step_job())])),
        )]);
        sources.opens_pull_requests = opens_pull_requests;
        let catalog = github_check_catalog(sources);
        let runs = &catalog.workflows[0].runs;
        match &expected {
            Some(expected) => assert_eq!(runs, expected, "{label}"),
            None => assert!(
                matches!(runs, GitHubCheckRuns::No(message) if message.contains("scope/**")),
                "{label}: {runs:?}"
            ),
        }
        assert_eq!(catalog.checks[0].runs.as_ref(), Some(runs), "{label}");
    }
}

#[test]
fn job_check_names_expand_matrices_or_defer_to_runtime() {
    let matrix_job = |name: Option<&str>, matrix: WorkflowValue| {
        let mut entries = vec![("strategy", map(&[("matrix", matrix)]))];
        if let Some(name) = name {
            entries.push(("name", s(name)));
        }
        map(&entries)
    };
    let os_and_python = || {
        vec![
            ("os", strs(&["linux", "mac"])),
            (
                "python",
                seq(&[WorkflowValue::Real(3.1), WorkflowValue::Integer(3)]),
            ),
        ]
    };
    let cases: Vec<(&str, WorkflowValue, &[&str], &[&str])> = vec![
        ("plain", step_job(), &["build"], &[]),
        ("named", map(&[("name", s("Build"))]), &["Build"], &[]),
        (
            "matrix suffix",
            matrix_job(Some("Test"), map(&os_and_python())),
            &[
                "Test (linux, 3)",
                "Test (linux, 3.1)",
                "Test (mac, 3)",
                "Test (mac, 3.1)",
            ],
            &[],
        ),
        (
            "matrix exclude",
            matrix_job(None, {
                let mut entries = os_and_python();
                entries.push((
                    "exclude",
                    seq(&[map(&[
                        ("os", s("mac")),
                        ("python", WorkflowValue::Integer(3)),
                    ])]),
                ));
                map(&entries)
            }),
            &["build (linux, 3)", "build (linux, 3.1)", "build (mac, 3.1)"],
            &[],
        ),
        (
            "include only",
            matrix_job(
                None,
                map(&[(
                    "include",
                    seq(&[
                        map(&[("os", s("linux")), ("shard", WorkflowValue::Integer(1))]),
                        map(&[("os", s("mac")), ("debug", WorkflowValue::Bool(true))]),
                    ]),
                )]),
            ),
            &["build (linux, 1)", "build (mac, true)"],
            &[],
        ),
        (
            "matrix substituted name",
            matrix_job(
                Some("Test on ${{ matrix.os }}/${{matrix.python}}"),
                map(&os_and_python()),
            ),
            &[
                "Test on linux/3",
                "Test on linux/3.1",
                "Test on mac/3",
                "Test on mac/3.1",
            ],
            &[],
        ),
        (
            "include with dimensions",
            matrix_job(None, {
                let mut entries = os_and_python();
                entries.push(("include", seq(&[map(&[("os", s("windows"))])])));
                map(&entries)
            }),
            &[],
            &["build"],
        ),
        (
            "matrix from JSON",
            matrix_job(None, s("${{ fromJSON(needs.plan.outputs.matrix) }}")),
            &[],
            &["build"],
        ),
        (
            "expression matrix value",
            matrix_job(None, map(&[("os", strs(&["linux", "${{ vars.RUNNER }}"]))])),
            &[],
            &["build"],
        ),
        (
            "expression include value",
            matrix_job(
                Some("Test on ${{ matrix.os }}"),
                map(&[("include", seq(&[map(&[("os", s("${{ vars.RUNNER }}"))])]))]),
            ),
            &[],
            &["build"],
        ),
        (
            "non scalar matrix value",
            matrix_job(None, map(&[("os", seq(&[map(&[("name", s("linux"))])]))])),
            &[],
            &["build"],
        ),
        (
            "matrix larger than GitHub allows",
            matrix_job(None, {
                let values = (0..10).map(|value| value.to_string()).collect::<Vec<_>>();
                let values = values.iter().map(String::as_str).collect::<Vec<_>>();
                let axes = (0..10)
                    .map(|axis| format!("axis{axis}"))
                    .collect::<Vec<_>>();
                map(&axes
                    .iter()
                    .map(|axis| (axis.as_str(), strs(&values)))
                    .collect::<Vec<_>>())
            }),
            &[],
            &["build"],
        ),
        (
            "context in name",
            map(&[("name", s("Deploy ${{ github.ref_name }}"))]),
            &[],
            &["build"],
        ),
        (
            "unknown matrix key in name",
            matrix_job(Some("Test ${{ matrix.arch }}"), map(&os_and_python())),
            &[],
            &["build"],
        ),
    ];
    for (label, job, expected_names, expected_runtime) in cases {
        let (names, runtime) = job_names(job, Vec::new());
        assert_eq!(names, expected_names, "{label}");
        assert_eq!(runtime, expected_runtime, "{label}");
    }
}

#[test]
fn reusable_calls_stop_past_the_depth_limit() {
    let chain = (1..=6)
        .map(|level| {
            let jobs = if level == 6 {
                map(&[("leaf", step_job())])
            } else {
                map(&[(
                    "next",
                    map(&[(
                        "uses",
                        s(&format!("./.github/workflows/l{}.yml", level + 1)),
                    )]),
                )])
            };
            file(
                &format!(".github/workflows/l{level}.yml"),
                workflow(map(&[("workflow_call", WorkflowValue::Null)]), jobs),
            )
        })
        .collect::<Vec<_>>();
    let (shallow, shallow_runtime) = job_names(
        map(&[("uses", s("./.github/workflows/l3.yml"))]),
        chain.clone(),
    );
    assert_eq!(shallow, ["build / next / next / next / leaf"]);
    assert!(shallow_runtime.is_empty());

    let (deep, deep_runtime) = job_names(map(&[("uses", s("./.github/workflows/l1.yml"))]), chain);
    assert!(deep.is_empty());
    assert_eq!(deep_runtime, ["build"]);
}
