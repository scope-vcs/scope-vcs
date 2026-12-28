use crate::{error::ApiError, state::AppState, vcs::github_export};
use scope_domain::{
    github::check_catalog::{
        GitHubCheckCatalog, GitHubCheckSources, GitHubWorkflowFile, WorkflowValue,
        github_check_catalog,
    },
    github::connection::GitHubConnection,
    github::connection_test::{
        GitHubConnectionTestResult, GitHubInstallationState, GitHubRepositoryFacts,
        test_github_connection,
    },
    repository::RepoRecord,
    requests::GitHubBranch,
};
use std::collections::HashMap;
use yaml_rust2::{
    Yaml, YamlLoader,
    parser::{Event, Parser},
};

const MAX_WORKFLOW_BYTES: u64 = 512 * 1024;
const MAX_WORKFLOW_NODES: usize = 100_000;
const MAX_WORKFLOW_EXPANDED_BYTES: usize = 4 * 1024 * 1024;
const MAX_WORKFLOW_NESTING: usize = 64;
const LARGEST_WORKFLOWS_READ: usize = 8;
const TOO_MANY_VALUES: &str = "The file expands to more values than Scope reads.";

pub(crate) async fn read_github_check_catalog(
    state: &AppState,
    connection: &GitHubConnection,
) -> Result<GitHubCheckCatalog, ApiError> {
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
    let (workflow_files, branch, workflow_states, runs_on_known_main) = tokio::try_join!(
        main_workflow_files(state, record.as_ref()),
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
    Ok(github_check_catalog(GitHubCheckSources {
        workflow_files,
        workflow_states,
        required_on_github: branch.map(|branch| branch.required).unwrap_or_default(),
        reported_on_main,
        opens_pull_requests: connection.review_bots.open_pull_requests,
    }))
}

async fn main_workflow_files(
    state: &AppState,
    record: Option<&RepoRecord>,
) -> Result<Vec<GitHubWorkflowFile>, ApiError> {
    let Some(record) = record else {
        return Ok(Vec::new());
    };
    let files = github_export::main_workflow_files(state, record, MAX_WORKFLOW_BYTES).await?;
    let mut read = ExpandedSize::default();
    Ok(files
        .into_iter()
        .map(|(path, content)| GitHubWorkflowFile {
            document: content
                .map_err(|_| "The file is larger than 512 KiB.".to_string())
                .and_then(|bytes| parse_workflow(&bytes, &mut read)),
            path,
        })
        .collect())
}

fn parse_workflow(bytes: &[u8], read: &mut ExpandedSize) -> Result<WorkflowValue, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "The file is not UTF-8 text.".to_string())?;
    let size = expanded_size(text)?;
    let read_with_file = read.plus(size);
    if !read_with_file.within_budget(LARGEST_WORKFLOWS_READ) {
        return Err(TOO_MANY_VALUES.to_string());
    }
    *read = read_with_file;
    let documents = YamlLoader::load_from_str(text).map_err(|error| error.to_string())?;
    documents
        .into_iter()
        .next()
        .map_or(Ok(WorkflowValue::Null), workflow_value)
}

fn expanded_size(text: &str) -> Result<ExpandedSize, String> {
    let mut nodes = ExpandedNodes::default();
    let mut parser = Parser::new_from_str(text);
    loop {
        match parser.next_token().map_err(|error| error.to_string())? {
            (Event::StreamEnd, _) => return Ok(nodes.total),
            (event, _) => nodes.read(event)?,
        }
    }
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
    fn add(&mut self, size: ExpandedSize) -> Result<(), String> {
        self.check_nesting(size)?;
        match self.open.last_mut() {
            Some((_, open)) => *open = open.holding(size),
            None => self.total = self.total.plus(size),
        }
        let expanded = self
            .open
            .iter()
            .fold(self.total, |expanded, (_, open)| expanded.plus(*open));
        if !expanded.within_budget(1) {
            return Err(TOO_MANY_VALUES.to_string());
        }
        Ok(())
    }

    fn check_nesting(&self, size: ExpandedSize) -> Result<(), String> {
        if self.open.len() + size.nesting > MAX_WORKFLOW_NESTING {
            return Err("The file nests values deeper than Scope reads.".to_string());
        }
        Ok(())
    }

    fn remember(&mut self, anchor: usize, size: ExpandedSize) {
        if anchor > 0 {
            self.anchors.insert(anchor, size);
            self.total = self.total.plus(size);
        }
    }

    fn read(&mut self, event: Event) -> Result<(), String> {
        match event {
            Event::Scalar(text, _, anchor, _) => {
                let size = ExpandedSize::scalar(&text);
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
            Event::SequenceStart(anchor, _) | Event::MappingStart(anchor, _) => {
                self.check_nesting(ExpandedSize::list())?;
                self.open.push((anchor, ExpandedSize::list()));
                Ok(())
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

fn workflow_value(yaml: Yaml) -> Result<WorkflowValue, String> {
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
                .collect::<Result<_, String>>()?,
        ),
        Yaml::Alias(_) | Yaml::BadValue => {
            return Err("The file has a value GitHub cannot read.".to_string());
        }
    })
}

fn mapping_key(key: Yaml) -> Result<String, String> {
    match key {
        Yaml::String(key) | Yaml::Real(key) => Ok(key),
        Yaml::Integer(key) => Ok(key.to_string()),
        Yaml::Boolean(key) => Ok(key.to_string()),
        Yaml::Null => Ok("null".to_string()),
        Yaml::Array(_) | Yaml::Hash(_) | Yaml::Alias(_) | Yaml::BadValue => {
            Err("The file uses a mapping key GitHub cannot read.".to_string())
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

    fn read(text: &str) -> Result<WorkflowValue, String> {
        parse_workflow(text.as_bytes(), &mut ExpandedSize::default())
    }

    #[test]
    fn workflow_files_have_a_nesting_limit() {
        assert!(read(&nested(MAX_WORKFLOW_NESTING, "a")).is_ok());
        let too_deep = read(&nested(MAX_WORKFLOW_NESTING + 1, "a")).unwrap_err();
        assert!(too_deep.contains("deeper"), "{too_deep}");

        let half = MAX_WORKFLOW_NESTING / 2;
        let through_alias = |levels: usize| {
            let (shared, using) = (nested(half, "a"), nested(levels, "*shared"));
            format!("shared: &shared {shared}\nusing: {using}\n")
        };
        assert!(read(&through_alias(half - 1)).is_ok());
        assert_eq!(read(&through_alias(half)), Err(too_deep));
    }

    #[test]
    fn the_workflow_files_of_a_project_share_a_size_limit() {
        let mut size = ExpandedSize {
            nodes: LARGEST_WORKFLOWS_READ * MAX_WORKFLOW_NODES - 3,
            ..ExpandedSize::default()
        };
        assert!(parse_workflow(b"[a, b]", &mut size).is_ok());
        assert_eq!(
            parse_workflow(b"[a, b]", &mut size),
            Err(TOO_MANY_VALUES.to_string())
        );
    }
}
