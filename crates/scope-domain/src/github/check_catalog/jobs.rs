use super::{BYTES_READ_PER_STEP, GitHubWorkflowFile, WorkflowUnread, WorkflowValue};

const REUSABLE_WORKFLOW_DEPTH_LIMIT: usize = 4;
const GITHUB_MATRIX_JOB_LIMIT: usize = 256;
const CATALOG_CHECK_LIMIT: usize = 10_000;
const CATALOG_NAME_BYTE_LIMIT: usize = 1024 * 1024;
const CATALOG_WORK_LIMIT: usize = 4_000_000;
const EXPRESSION_OPEN: &str = "${{";
const EXPRESSION_CLOSE: &str = "}}";

type Combination = Vec<(String, String)>;

pub(super) struct JobCheck {
    pub(super) name: String,
    pub(super) conditional: bool,
}

pub(super) struct WorkflowJobs {
    pub(super) checks: Vec<JobCheck>,
    pub(super) runtime_named: Vec<String>,
    pub(super) complete: bool,
}

pub(super) struct CheckBudget {
    checks: usize,
    name_bytes: usize,
    work: usize,
    exceeded: bool,
}

impl Default for CheckBudget {
    fn default() -> Self {
        Self {
            checks: CATALOG_CHECK_LIMIT,
            name_bytes: CATALOG_NAME_BYTE_LIMIT,
            work: CATALOG_WORK_LIMIT,
            exceeded: false,
        }
    }
}

impl CheckBudget {
    fn spend_checks(&mut self, checks: usize) -> Option<()> {
        self.checks = self.or_exceeded(self.checks.checked_sub(checks))?;
        Some(())
    }

    pub(super) fn spend_name(&mut self, bytes: usize) -> Option<()> {
        self.name_bytes = self.or_exceeded(self.name_bytes.checked_sub(bytes))?;
        Some(())
    }

    pub(super) fn spend_work(&mut self, steps: usize) -> Option<()> {
        let left = self.or_exceeded(self.work.checked_sub(steps));
        self.work = left.unwrap_or(0);
        left.map(|_| ())
    }

    fn render(&mut self, name: &mut String, piece: &str) -> Option<()> {
        self.spend_work(piece.len() / BYTES_READ_PER_STEP)?;
        let length = name.len() + piece.len();
        self.or_exceeded((length <= self.name_bytes).then_some(()))?;
        name.push_str(piece);
        Some(())
    }

    fn or_exceeded<T>(&mut self, left: Option<T>) -> Option<T> {
        self.exceeded |= left.is_none();
        left
    }
}

pub(super) fn workflow_jobs(
    document: &WorkflowValue,
    path: &str,
    files: &[GitHubWorkflowFile],
    budget: &mut CheckBudget,
) -> WorkflowJobs {
    let mut result = WorkflowJobs {
        checks: Vec::new(),
        runtime_named: Vec::new(),
        complete: true,
    };
    for (id, job) in jobs(document) {
        budget.exceeded = false;
        let checks = job_checks(id, job, files, &mut vec![path], budget).and_then(|checks| {
            budget.spend_name(path.len() * checks.len())?;
            Some(checks)
        });
        match checks {
            Some(checks) => result.checks.extend(checks),
            None if budget.exceeded => result.complete = false,
            None if budget.spend_name(id.len()).is_none() => result.complete = false,
            None => result.runtime_named.push(id.clone()),
        }
    }
    result
}

fn jobs(document: &WorkflowValue) -> &[(String, WorkflowValue)] {
    document
        .get("jobs")
        .and_then(WorkflowValue::entries)
        .unwrap_or_default()
}

fn job_checks<'a>(
    id: &str,
    job: &WorkflowValue,
    files: &'a [GitHubWorkflowFile],
    callers: &mut Vec<&'a str>,
    budget: &mut CheckBudget,
) -> Option<Vec<JobCheck>> {
    let display = job
        .get("name")
        .and_then(WorkflowValue::scalar_text)
        .unwrap_or_else(|| id.to_string());
    let conditional = job.get("if").is_some();
    let matrix = job
        .get("strategy")
        .and_then(|strategy| strategy.get("matrix"));
    if let Some(uses) = job.get("uses") {
        if matrix.is_some() || display.contains(EXPRESSION_OPEN) {
            return None;
        }
        let called = called_checks(uses, files, callers, budget)?;
        return called
            .into_iter()
            .map(|check| {
                budget.spend_name(display.len() + " / ".len() + check.name.len())?;
                Some(JobCheck {
                    name: format!("{display} / {}", check.name),
                    conditional: conditional || check.conditional,
                })
            })
            .collect();
    }
    let combinations = match matrix {
        Some(matrix) => combinations(matrix, budget)?,
        None => vec![Vec::new()],
    };
    budget.spend_checks(combinations.len())?;
    combinations
        .iter()
        .map(|combination| {
            let name = check_name(&display, combination, budget)?;
            budget.spend_name(name.len())?;
            Some(JobCheck { name, conditional })
        })
        .collect()
}

fn called_checks<'a>(
    uses: &WorkflowValue,
    files: &'a [GitHubWorkflowFile],
    callers: &mut Vec<&'a str>,
    budget: &mut CheckBudget,
) -> Option<Vec<JobCheck>> {
    let WorkflowValue::String(uses) = uses else {
        return None;
    };
    let path = uses.strip_prefix("./")?;
    if callers.len() > REUSABLE_WORKFLOW_DEPTH_LIMIT {
        return None;
    }
    budget.spend_work(files.len() + 1)?;
    let file = files.iter().find(|file| file.path == path)?;
    if callers.contains(&file.path.as_str()) {
        return None;
    }
    let document = match &file.document {
        Ok(document) => document,
        Err(WorkflowUnread::ByGitHub(_)) => return None,
        Err(WorkflowUnread::ByScope(_)) => return budget.or_exceeded(None),
    };
    budget.spend_work(document.reading_steps())?;
    callers.push(&file.path);
    let checks = jobs(document)
        .iter()
        .try_fold(Vec::new(), |mut checks, (id, job)| {
            checks.extend(job_checks(id, job, files, callers, budget)?);
            Some(checks)
        });
    callers.pop();
    checks
}

fn combinations(matrix: &WorkflowValue, budget: &mut CheckBudget) -> Option<Vec<Combination>> {
    let WorkflowValue::Mapping(entries) = matrix else {
        return None;
    };
    let mut include = None;
    let mut exclude = None;
    let mut dimensions = Vec::new();
    for (key, value) in entries {
        match key.as_str() {
            "include" => include = Some(value),
            "exclude" => exclude = Some(value),
            _ => dimensions.push((key, scalar_list(value)?)),
        }
    }
    match (dimensions.is_empty(), include) {
        (false, Some(_)) => None,
        (true, Some(include)) => {
            entry_list(include).filter(|entries| entries.len() <= GITHUB_MATRIX_JOB_LIMIT)
        }
        (true, None) => Some(vec![Vec::new()]),
        (false, None) => {
            let excluded = match exclude {
                Some(exclude) => entry_list(exclude)?,
                None => Vec::new(),
            };
            let size = dimensions.iter().try_fold(1_usize, |size, (_, values)| {
                size.checked_mul(values.len())
                    .filter(|size| *size <= GITHUB_MATRIX_JOB_LIMIT)
            })?;
            let combination_bytes = dimensions
                .iter()
                .map(|(key, values)| key.len() + values.iter().map(String::len).max().unwrap_or(0))
                .sum::<usize>();
            budget.or_exceeded(
                size.checked_mul(combination_bytes)
                    .filter(|bytes| *bytes <= CATALOG_NAME_BYTE_LIMIT),
            )?;
            let excluded_pairs = excluded.iter().map(|entry| entry.len() + 1).sum::<usize>();
            let combination_steps = dimensions.len() + combination_bytes / BYTES_READ_PER_STEP;
            let most_combinations = dimensions
                .iter()
                .map(|(_, values)| values.len().max(1))
                .fold(1, usize::saturating_mul);
            budget.spend_work(
                (dimensions.len() + excluded_pairs)
                    .saturating_mul(combination_steps)
                    .saturating_mul(most_combinations),
            )?;
            let product =
                dimensions
                    .iter()
                    .fold(vec![Vec::new()], |combinations, (key, values)| {
                        combinations
                            .iter()
                            .flat_map(|combination: &Combination| {
                                values.iter().map(move |value| {
                                    let mut next = combination.clone();
                                    next.push(((*key).clone(), value.clone()));
                                    next
                                })
                            })
                            .collect::<Vec<_>>()
                    });
            Some(
                product
                    .into_iter()
                    .filter(|combination| {
                        !excluded.iter().any(|entry| {
                            entry
                                .iter()
                                .all(|pair| combination.iter().any(|candidate| candidate == pair))
                        })
                    })
                    .collect(),
            )
        }
    }
}

fn literal_text(value: &WorkflowValue) -> Option<String> {
    value
        .scalar_text()
        .filter(|text| !text.contains(EXPRESSION_OPEN))
}

fn scalar_list(value: &WorkflowValue) -> Option<Vec<String>> {
    value.items()?.iter().map(literal_text).collect()
}

fn entry_list(value: &WorkflowValue) -> Option<Vec<Combination>> {
    value
        .items()?
        .iter()
        .map(|item| {
            item.entries()?
                .iter()
                .map(|(key, value)| literal_text(value).map(|text| (key.clone(), text)))
                .collect()
        })
        .collect()
}

fn check_name(
    display: &str,
    combination: &[(String, String)],
    budget: &mut CheckBudget,
) -> Option<String> {
    budget.spend_work(combination.len() + display.len() / BYTES_READ_PER_STEP + 1)?;
    let mut rendered = String::new();
    if !display.contains(EXPRESSION_OPEN) {
        budget.render(&mut rendered, display)?;
        for (index, (_, value)) in combination.iter().enumerate() {
            budget.render(&mut rendered, if index == 0 { " (" } else { ", " })?;
            budget.render(&mut rendered, value)?;
        }
        if !combination.is_empty() {
            budget.render(&mut rendered, ")")?;
        }
        return Some(rendered);
    }
    let mut rest = display;
    while let Some(start) = rest.find(EXPRESSION_OPEN) {
        budget.render(&mut rendered, &rest[..start])?;
        let expression = &rest[start + EXPRESSION_OPEN.len()..];
        let end = expression.find(EXPRESSION_CLOSE)?;
        let key = expression[..end].trim().strip_prefix("matrix.")?;
        let steps_per_axis = 1 + key.len() / BYTES_READ_PER_STEP;
        budget.spend_work(combination.len().saturating_mul(steps_per_axis))?;
        let (_, value) = combination.iter().find(|(candidate, _)| candidate == key)?;
        budget.render(&mut rendered, value)?;
        rest = &expression[end + EXPRESSION_CLOSE.len()..];
    }
    budget.render(&mut rendered, rest)?;
    Some(rendered)
}

#[cfg(test)]
mod tests {
    use super::super::{
        GITHUB_BRANCH_FILTER_TOO_LONG_MESSAGE, GITHUB_CHECKS_NOT_LISTED_MESSAGE, GitHubCheckRuns,
        Summarized, summarize_workflow, triggers::ScopePushes,
    };
    use super::*;

    fn axis(values: &[&str]) -> WorkflowValue {
        WorkflowValue::Sequence(
            values
                .iter()
                .map(|value| WorkflowValue::String((*value).to_string()))
                .collect(),
        )
    }

    #[test]
    fn a_matrix_is_expanded_only_within_the_name_budget() {
        let value = "v".repeat(16 * 1024);
        let shards = (0..256).map(|shard| shard.to_string()).collect::<Vec<_>>();
        let shards = shards.iter().map(String::as_str).collect::<Vec<_>>();
        let large = (0..15)
            .map(|axis_index| (format!("axis{axis_index}"), axis(&[value.as_str()])))
            .chain([("shard".to_string(), axis(&shards))])
            .collect::<Vec<_>>();
        assert!(
            combinations(&WorkflowValue::Mapping(large), &mut CheckBudget::default()).is_none()
        );

        let small = vec![
            ("os".to_string(), axis(&["linux", "macos"])),
            ("shard".to_string(), axis(&shards[..100])),
        ];
        assert_eq!(
            combinations(&WorkflowValue::Mapping(small), &mut CheckBudget::default())
                .map(|all| all.len()),
            Some(200)
        );

        let wide = (0..15_000)
            .map(|value| value.to_string())
            .collect::<Vec<_>>();
        let wide = wide.iter().map(String::as_str).collect::<Vec<_>>();
        let emptied = vec![
            ("a".to_string(), axis(&wide)),
            ("b".to_string(), axis(&wide)),
            ("c".to_string(), axis(&[])),
        ];
        assert!(
            combinations(
                &WorkflowValue::Mapping(emptied),
                &mut CheckBudget::default()
            )
            .is_none()
        );
    }

    #[test]
    fn a_name_stops_rendering_at_the_byte_limit() {
        let check_name = |display: &str, combination: &[(String, String)], name_bytes| {
            let mut budget = CheckBudget {
                name_bytes,
                ..CheckBudget::default()
            };
            super::check_name(display, combination, &mut budget)
        };
        let value = ("x".to_string(), "v".repeat(1000));
        let display = "${{ matrix.x }}".repeat(20);
        assert_eq!(
            check_name(&display, std::slice::from_ref(&value), 20_000).map(|name| name.len()),
            Some(20_000)
        );
        assert_eq!(
            check_name(&display, std::slice::from_ref(&value), 19_999),
            None
        );
        assert_eq!(
            check_name("Test", &[value.clone(), ("y".into(), "1".into())], 1_100).as_deref(),
            Some(format!("Test ({}, 1)", value.1).as_str())
        );
        assert_eq!(check_name("Test", &[value], 1_000), None);
    }

    fn text(value: &str) -> WorkflowValue {
        WorkflowValue::String(value.to_string())
    }

    fn mapping<K: Into<String>>(entries: Vec<(K, WorkflowValue)>) -> WorkflowValue {
        let entries = entries.into_iter();
        WorkflowValue::Mapping(entries.map(|(key, value)| (key.into(), value)).collect())
    }

    fn workflow(path: &str, on: WorkflowValue, jobs: WorkflowValue) -> GitHubWorkflowFile {
        GitHubWorkflowFile {
            path: path.to_string(),
            document: Ok(mapping(vec![("on", on), ("jobs", jobs)])),
        }
    }

    fn one_job(job: Vec<(&str, WorkflowValue)>) -> GitHubWorkflowFile {
        workflow("a", text("push"), mapping(vec![("a", mapping(job))]))
    }

    fn listed(files: &[GitHubWorkflowFile], budget: &mut CheckBudget) -> Summarized {
        let pushes = ScopePushes {
            request_branch: "scope/requests/a".to_string(),
            base_branch: "main".to_string(),
            opens_pull_requests: true,
        };
        summarize_workflow(&files[0], true, &pushes, files, budget).unwrap()
    }

    fn steps(files: &[GitHubWorkflowFile]) -> usize {
        let mut budget = CheckBudget::default();
        assert!(listed(files, &mut budget).complete);
        CATALOG_WORK_LIMIT - budget.work
    }

    fn matrix(axes: usize, exclude: usize) -> WorkflowValue {
        let excluded = mapping(vec![("axis0", text("e"))]);
        let exclude = (
            "exclude".to_string(),
            WorkflowValue::Sequence(vec![excluded; exclude]),
        );
        let axes = (0..axes).map(|index| {
            let values = ["a", "b", "c", "d"];
            let count = if index == 0 { values.len() } else { 1 };
            (format!("axis{index}"), axis(&values[..count]))
        });
        mapping(vec![("matrix", mapping(axes.chain([exclude]).collect()))])
    }

    #[test]
    fn listing_checks_pays_for_the_work_it_does() {
        let calls = || one_job(vec![("uses", text("./called"))]);
        let called = |jobs: usize| {
            let jobs = (0..jobs).map(|job| (job.to_string(), mapping::<&str>(Vec::new())));
            workflow("called", text("push"), mapping(jobs.collect()))
        };
        let other = workflow("other", text("push"), WorkflowValue::Null);
        let among =
            |others: usize| [vec![calls(), called(1)], vec![other.clone(); others]].concat();
        assert!(steps(&among(400)) >= steps(&among(0)) + 400);
        assert!(steps(&[calls(), called(400)]) >= steps(&[calls(), called(1)]) + 400);

        let with_matrix = |name: &str, axes, exclude| {
            let strategy = ("strategy", matrix(axes, exclude));
            steps(&[one_job(vec![("name", text(name)), strategy])])
        };
        let combinations = 4;
        assert!(with_matrix("a", 40, 0) >= 40 * 40 * combinations);
        let excluding = with_matrix("a", 1, 400) - with_matrix("a", 1, 0);
        assert!((400 * combinations..=800 * combinations).contains(&excluding));
        for decimal in [-5e-324, -f64::MIN_POSITIVE, f64::MIN] {
            let decimal = WorkflowValue::Real(decimal);
            let written = decimal.scalar_text().unwrap().len();
            assert!(decimal.reading_steps() >= written / BYTES_READ_PER_STEP);
        }
        let named = |times: usize| "${{ matrix.axis0 }}".repeat(times);
        assert!(with_matrix(&named(101), 40, 0) >= with_matrix(&named(1), 40, 0) + 100 * 40);
        let spaced = |spaces| format!("${{{{{}matrix.axis0}}}}", " ".repeat(spaces));
        assert!(with_matrix(&spaced(1_600), 1, 0) >= with_matrix(&spaced(0), 1, 0) + 100);

        let filter = |kind: &str, length: usize| {
            let on = mapping(vec![(
                "push",
                mapping(vec![(kind, text(&"*".repeat(length)))]),
            )]);
            workflow("a", on, WorkflowValue::Null)
        };
        assert!(steps(&[filter("branches", 1_000)]) >= 1_000 * 8);
        assert!(steps(&[filter("branches-ignore", 1_000)]) >= 1_000 * 8);
    }

    #[test]
    fn a_branch_filter_too_long_to_read_leaves_the_rest_of_the_list_alone() {
        let filtered = |event: &str| {
            let long = mapping(vec![("branches", text(&"a".repeat(1_001)))]);
            let mut on = vec![("push", WorkflowValue::Null)];
            on.retain(|(other, _)| *other != event);
            on.push((event, long));
            workflow(
                "a",
                mapping(on),
                mapping(vec![("test", mapping::<&str>(vec![]))]),
            )
        };
        let too_long = GitHubCheckRuns::Maybe(GITHUB_BRANCH_FILTER_TOO_LONG_MESSAGE.to_string());
        for (event, runs) in [
            ("push", too_long.clone()),
            ("pull_request", too_long),
            ("workflow_run", GitHubCheckRuns::Yes),
        ] {
            let mut budget = CheckBudget::default();
            let list = listed(&[filtered(event)], &mut budget);
            assert_eq!((list.complete, list.workflow.runs), (true, runs));
            assert_eq!(list.checks.len(), 1);
            assert!(CATALOG_WORK_LIMIT - budget.work < 100);
        }
    }

    #[test]
    fn a_list_cut_short_by_any_limit_says_so() {
        let not_listed = GitHubCheckRuns::Maybe(GITHUB_CHECKS_NOT_LISTED_MESSAGE.to_string());
        let job = || one_job(vec![("name", text("Test")), ("strategy", matrix(2, 0))]);
        let events = WorkflowValue::Sequence(vec![text("push"), text(&"e".repeat(100))]);
        let runtime = mapping(vec![(
            "j".repeat(100),
            mapping(vec![("uses", text("else"))]),
        )]);
        let unread = GitHubWorkflowFile {
            path: "called".to_string(),
            document: Err(WorkflowUnread::ByScope("too large".to_string())),
        };
        let whole = CheckBudget::default;
        for (files, mut budget) in [
            (
                vec![job()],
                CheckBudget {
                    work: 10,
                    ..whole()
                },
            ),
            (
                vec![job()],
                CheckBudget {
                    checks: 0,
                    ..whole()
                },
            ),
            (
                vec![job()],
                CheckBudget {
                    name_bytes: 10,
                    ..whole()
                },
            ),
            (
                vec![workflow("a", events, WorkflowValue::Null)],
                CheckBudget {
                    name_bytes: 50,
                    ..whole()
                },
            ),
            (
                vec![workflow("a", text("push"), runtime)],
                CheckBudget {
                    name_bytes: 50,
                    ..whole()
                },
            ),
            (
                vec![one_job(vec![("uses", text("./called"))]), unread],
                whole(),
            ),
        ] {
            let cut = listed(&files, &mut budget);
            assert_eq!(
                (cut.complete, cut.workflow.runs),
                (false, not_listed.clone())
            );
            assert!(cut.checks.is_empty());
            assert!(cut.workflow.runtime_named_jobs.is_empty());
            assert!(cut.workflow.triggers.iter().all(|event| event == "push"));
        }
    }

    #[test]
    fn nothing_more_is_listed_once_the_work_is_spent() {
        let files = [one_job(vec![("strategy", matrix(2, 0))])];
        let mut budget = CheckBudget {
            work: 10,
            ..CheckBudget::default()
        };
        assert!(!listed(&files, &mut budget).complete);
        assert_eq!(budget.work, 0);
    }

    #[test]
    fn the_path_repeated_for_every_check_counts_towards_the_size_of_the_list() {
        let mut long_path = one_job(Vec::new());
        long_path.path = format!("{}/a.yml", "p".repeat(1_000));
        let mut budget = CheckBudget::default();
        assert!(listed(&[long_path], &mut budget).complete);
        assert!(CATALOG_NAME_BYTE_LIMIT - budget.name_bytes >= 1_000);
    }
}
