use crate::{
    error::ApiError,
    runtime_budgets::{CheckListPermit, RuntimePermit},
    state::AppState,
    vcs::github_export::{self, MainWorkflowFiles},
};
use scope_domain::{
    github::check_catalog::{
        GitHubCheckCatalog, GitHubCheckSources, GitHubWorkflowFile, WorkflowUnread, WorkflowValue,
        github_check_catalog,
    },
    github::connection::GitHubConnection,
    github::connection_test::{
        GitHubConnectionTestResult, GitHubInstallationState, GitHubRepositoryFacts,
        test_github_connection,
    },
    requests::GitHubBranch,
};
use std::collections::HashMap;
use yaml_rust2::{
    Yaml, YamlLoader,
    parser::{Event, Parser, Tag},
    scanner::ScanError,
};

const MAX_WORKFLOW_BYTES: u64 = 512 * 1024;
const MAX_WORKFLOW_NODES: usize = 100_000;
const MAX_WORKFLOW_EXPANDED_BYTES: usize = 4 * 1024 * 1024;
const MAX_WORKFLOW_NESTING: usize = 64;
const LARGEST_WORKFLOWS_READ: usize = 4;
const MAX_YAML_ERROR_CHARS: usize = 200;
const TOO_MANY_VALUES: &str = "The file expands to more values than Scope reads.";

pub(crate) async fn read_github_check_catalog(
    state: &AppState,
    connection: &GitHubConnection,
    user_id: &str,
) -> Result<(GitHubCheckCatalog, RuntimePermit), ApiError> {
    let app = state.github_app()?;
    let installation_id = connection.installation_id;
    let full_name = &connection.github_full_name;
    let main = GitHubBranch::Main.name();
    let repositories = state.metadata.repositories();
    let record = repositories
        .repository_record(&connection.repository_id)
        .await?;
    let known_main = match &record {
        Some(record) => {
            github_export::newest_known_github_main(state, record, connection.github_repository_id)
                .await?
        }
        None => None,
    };
    let runs_on_known_main = async {
        let oid = known_main?;
        let runs = app
            .commit_check_runs(installation_id, full_name, &oid)
            .await;
        Some((oid, runs))
    };
    let (branch, workflow_states, runs_on_known_main) = tokio::try_join!(
        app.branch_checks(installation_id, full_name, &main),
        app.workflow_states(installation_id, full_name),
        async { Ok(runs_on_known_main.await) },
    )?;
    let runs = match (&branch, runs_on_known_main) {
        (None, _) => None,
        (Some(branch), Some((oid, runs))) if oid == branch.head_oid => runs?,
        (Some(branch), _) => {
            app.commit_check_runs(installation_id, full_name, &branch.head_oid)
                .await?
        }
    };
    let reported_on_main = runs
        .unwrap_or_default()
        .into_iter()
        .map(|run| run.name)
        .collect();
    let required_on_github = branch.map(|branch| branch.required).unwrap_or_default();
    let opens_pull_requests = connection.review_bots.open_pull_requests;
    let permit = state.runtime_budgets.admit_check_list(user_id).await?;
    let on_main = match &record {
        Some(record) => {
            github_export::main_workflow_files(state, record, MAX_WORKFLOW_BYTES).await?
        }
        None => MainWorkflowFiles::default(),
    };
    tokio::task::spawn_blocking(move || {
        let CheckListPermit { making, until_sent } = permit;
        let catalog = github_check_catalog(GitHubCheckSources {
            workflow_files: read_workflows(on_main.read),
            workflow_files_left_out: on_main.left_out,
            workflow_states,
            required_on_github,
            reported_on_main,
            opens_pull_requests,
        });
        drop(making);
        (catalog, until_sent)
    })
    .await
    .map_err(ApiError::internal)
}

fn read_workflows(files: Vec<(String, Result<Vec<u8>, u64>)>) -> Vec<GitHubWorkflowFile> {
    let mut read = ExpandedSize::default();
    files
        .into_iter()
        .map(|(path, content)| GitHubWorkflowFile {
            document: content
                .map_err(|_| by_scope("The file is larger than 512 KiB."))
                .and_then(|bytes| parse_workflow(&bytes, &mut read)),
            path,
        })
        .collect()
}

fn yaml_error(error: ScanError) -> WorkflowUnread {
    let error = error.to_string();
    WorkflowUnread::ByGitHub(error.chars().take(MAX_YAML_ERROR_CHARS).collect())
}

fn by_github(error: &str) -> WorkflowUnread {
    WorkflowUnread::ByGitHub(error.to_string())
}

fn by_scope(error: &str) -> WorkflowUnread {
    WorkflowUnread::ByScope(error.to_string())
}

fn parse_workflow(bytes: &[u8], read: &mut ExpandedSize) -> Result<WorkflowValue, WorkflowUnread> {
    let text = std::str::from_utf8(bytes).map_err(|_| by_github("The file is not UTF-8 text."))?;
    let too_many_values = || by_scope(TOO_MANY_VALUES);
    if !read.within_budget(LARGEST_WORKFLOWS_READ) {
        return Err(too_many_values());
    }
    let mut nodes = ExpandedNodes::default();
    let counted = nodes.read_all(text);
    *read = read.plus(nodes.expanded());
    counted?;
    if !read.within_budget(LARGEST_WORKFLOWS_READ) {
        return Err(too_many_values());
    }
    let documents = YamlLoader::load_from_str(text).map_err(yaml_error)?;
    documents
        .into_iter()
        .next()
        .map_or(Ok(WorkflowValue::Null), workflow_value)
}

#[derive(Clone, Copy, Default)]
struct ExpandedSize {
    nodes: usize,
    bytes: usize,
    nesting: usize,
}

impl ExpandedSize {
    fn scalar(text: &str) -> Self {
        Self {
            nodes: 1,
            bytes: text.len(),
            nesting: 0,
        }
    }

    fn list() -> Self {
        Self {
            nodes: 1,
            bytes: 0,
            nesting: 1,
        }
    }

    fn tagged(self, tag: Option<Tag>) -> Self {
        let bytes = tag.map_or(0, |tag| tag.handle.len() + tag.suffix.len());
        Self {
            bytes: self.bytes.saturating_add(bytes),
            ..self
        }
    }

    fn plus(self, other: Self) -> Self {
        Self {
            nodes: self.nodes.saturating_add(other.nodes),
            bytes: self.bytes.saturating_add(other.bytes),
            nesting: self.nesting,
        }
    }

    fn holding(self, item: Self) -> Self {
        Self {
            nesting: self.nesting.max(item.nesting + 1),
            ..self.plus(item)
        }
    }

    fn within_budget(self, files: usize) -> bool {
        self.nodes <= files * MAX_WORKFLOW_NODES
            && self.bytes <= files * MAX_WORKFLOW_EXPANDED_BYTES
    }
}

#[derive(Default)]
struct ExpandedNodes {
    anchors: HashMap<usize, ExpandedSize>,
    open: Vec<(usize, ExpandedSize)>,
    total: ExpandedSize,
}

impl ExpandedNodes {
    fn add(&mut self, size: ExpandedSize) -> Result<(), WorkflowUnread> {
        self.check_nesting(size)?;
        match self.open.last_mut() {
            Some((_, open)) => *open = open.holding(size),
            None => self.total = self.total.plus(size),
        }
        self.check_size()
    }

    fn read_all(&mut self, text: &str) -> Result<(), WorkflowUnread> {
        let mut parser = Parser::new_from_str(text);
        loop {
            match parser.next_token().map_err(yaml_error)? {
                (Event::StreamEnd, _) => return Ok(()),
                (event, _) => self.read(event)?,
            }
        }
    }

    fn expanded(&self) -> ExpandedSize {
        self.open
            .iter()
            .fold(self.total, |expanded, (_, open)| expanded.plus(*open))
    }

    fn check_size(&self) -> Result<(), WorkflowUnread> {
        if !self.expanded().within_budget(1) {
            return Err(by_scope(TOO_MANY_VALUES));
        }
        Ok(())
    }

    fn check_nesting(&self, size: ExpandedSize) -> Result<(), WorkflowUnread> {
        if self.open.len() + size.nesting > MAX_WORKFLOW_NESTING {
            return Err(by_scope("The file nests values deeper than Scope reads."));
        }
        Ok(())
    }

    fn remember(&mut self, anchor: usize, size: ExpandedSize) {
        if anchor > 0 {
            self.anchors.insert(anchor, size);
            self.total = self.total.plus(size);
        }
    }

    fn read(&mut self, event: Event) -> Result<(), WorkflowUnread> {
        match event {
            Event::Scalar(text, _, anchor, tag) => {
                let size = ExpandedSize::scalar(&text).tagged(tag);
                self.remember(anchor, size);
                self.add(size)
            }
            Event::Alias(anchor) => {
                let size = self.anchors.get(&anchor).copied().unwrap_or_default();
                self.add(ExpandedSize {
                    nodes: size.nodes.saturating_add(1),
                    ..size
                })
            }
            Event::SequenceStart(anchor, tag) | Event::MappingStart(anchor, tag) => {
                let list = ExpandedSize::list().tagged(tag);
                self.check_nesting(list)?;
                self.open.push((anchor, list));
                self.check_size()
            }
            Event::SequenceEnd | Event::MappingEnd => match self.open.pop() {
                Some((anchor, size)) => {
                    self.remember(anchor, size);
                    self.add(size)
                }
                None => Ok(()),
            },
            Event::Nothing
            | Event::StreamStart
            | Event::StreamEnd
            | Event::DocumentStart
            | Event::DocumentEnd => Ok(()),
        }
    }
}

fn workflow_value(yaml: Yaml) -> Result<WorkflowValue, WorkflowUnread> {
    Ok(match yaml {
        Yaml::Null => WorkflowValue::Null,
        Yaml::Boolean(value) => WorkflowValue::Bool(value),
        Yaml::Integer(value) => WorkflowValue::Integer(value),
        Yaml::Real(text) => text
            .parse()
            .map_or(WorkflowValue::String(text), WorkflowValue::Real),
        Yaml::String(value) => WorkflowValue::String(value),
        Yaml::Array(items) => WorkflowValue::Sequence(
            items
                .into_iter()
                .map(workflow_value)
                .collect::<Result<_, _>>()?,
        ),
        Yaml::Hash(entries) => WorkflowValue::Mapping(
            entries
                .into_iter()
                .map(|(key, value)| Ok((mapping_key(key)?, workflow_value(value)?)))
                .collect::<Result<_, WorkflowUnread>>()?,
        ),
        Yaml::Alias(_) | Yaml::BadValue => {
            return Err(by_github("The file has a value GitHub cannot read."));
        }
    })
}

fn mapping_key(key: Yaml) -> Result<String, WorkflowUnread> {
    match key {
        Yaml::String(key) | Yaml::Real(key) => Ok(key),
        Yaml::Integer(key) => Ok(key.to_string()),
        Yaml::Boolean(key) => Ok(key.to_string()),
        Yaml::Null => Ok("null".to_string()),
        Yaml::Array(_) | Yaml::Hash(_) | Yaml::Alias(_) | Yaml::BadValue => {
            Err(by_github("The file uses a mapping key GitHub cannot read."))
        }
    }
}

pub(crate) async fn run_github_connection_test(
    state: &AppState,
    connection: &GitHubConnection,
) -> Result<Vec<GitHubConnectionTestResult>, ApiError> {
    let app = state.github_app()?;
    let installation = app.installation(connection.installation_id).await?;
    let repository = if installation.state == GitHubInstallationState::Active {
        app.repository(connection.installation_id, connection.github_repository_id)
            .await?
            .map(|repository| GitHubRepositoryFacts {
                full_name: repository.full_name,
                private: repository.private,
            })
    } else {
        None
    };
    Ok(test_github_connection(
        connection,
        &installation,
        repository.as_ref(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nested(levels: usize, value: &str) -> String {
        format!("{}{value}{}", "[".repeat(levels), "]".repeat(levels))
    }

    fn read(text: &str) -> Result<WorkflowValue, WorkflowUnread> {
        parse_workflow(text.as_bytes(), &mut ExpandedSize::default())
    }

    #[test]
    fn workflow_files_have_a_nesting_limit() {
        assert!(read(&nested(MAX_WORKFLOW_NESTING, "a")).is_ok());
        let too_deep = read(&nested(MAX_WORKFLOW_NESTING + 1, "a")).unwrap_err();
        assert!(matches!(&too_deep, WorkflowUnread::ByScope(error) if error.contains("deeper")));

        let half = MAX_WORKFLOW_NESTING / 2;
        let through_alias = |levels: usize| {
            let (shared, using) = (nested(half, "a"), nested(levels, "*shared"));
            format!("shared: &shared {shared}\nusing: {using}\n")
        };
        assert!(read(&through_alias(half - 1)).is_ok());
        assert_eq!(read(&through_alias(half)), Err(too_deep));
    }

    #[test]
    fn a_reading_error_never_repeats_a_long_file() {
        let key = "k".repeat(10_000);
        let error = read(&format!("? {key}\n: a\n? {key}\n: b\n")).unwrap_err();
        let WorkflowUnread::ByGitHub(error) = error else {
            panic!("{error:?}");
        };
        assert_eq!(error.chars().count(), MAX_YAML_ERROR_CHARS);
    }

    #[test]
    fn everything_the_reader_copies_counts_towards_the_size_of_a_file() {
        let size = |text: &str| {
            let mut size = ExpandedSize::default();
            parse_workflow(text.as_bytes(), &mut size).unwrap();
            size.bytes
        };
        for value in ["a", "[a]", "{a: a}"] {
            let tagged = |tag: &str| format!("%TAG ! tag:{tag}\n---\n[!x {value}, !x {value}]\n");
            let longer = "a".repeat(100);
            assert_eq!(
                size(&tagged(&longer)) - size(&tagged("a")),
                2 * 99,
                "{value}"
            );
        }
    }

    #[test]
    fn the_workflow_files_of_a_project_share_a_size_limit() {
        let mut size = ExpandedSize {
            nodes: LARGEST_WORKFLOWS_READ * MAX_WORKFLOW_NODES - 3,
            ..ExpandedSize::default()
        };
        assert!(parse_workflow(b"[a, b]", &mut size).is_ok());
        assert!(parse_workflow(b"[a, b", &mut size).is_err());
        assert_eq!(size.nodes, LARGEST_WORKFLOWS_READ * MAX_WORKFLOW_NODES + 3);
        assert_eq!(
            parse_workflow(b"[a, b]", &mut size),
            Err(by_scope(TOO_MANY_VALUES))
        );
    }
}
