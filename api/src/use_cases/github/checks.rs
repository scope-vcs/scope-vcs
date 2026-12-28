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
use std::{collections::HashMap, str::Chars};
use yaml_rust2::{
    Yaml, YamlLoader,
    parser::{Event, Parser, Tag},
    scanner::{ScanError, Scanner},
};

const MAX_WORKFLOW_BYTES: u64 = 512 * 1024;
const MAX_WORKFLOW_NODES: usize = 100_000;
const MAX_WORKFLOW_EXPANDED_BYTES: usize = 4 * 1024 * 1024;
const MAX_WORKFLOW_NESTING: usize = 64;
const LARGEST_WORKFLOWS_READ: usize = 4;
const MAX_READING_STEPS: usize = 2_000_000;
const OPEN_LISTS_PER_STEP: usize = 8;
const MAX_YAML_ERROR_CHARS: usize = 200;
const TOO_MANY_VALUES: &str = "The file expands to more values than Scope reads.";
const BYTE_ORDER_MARK: char = '\u{feff}';
const UNREADABLE_KEY: &str = "The file uses a mapping key GitHub cannot read.";
const TOO_MUCH_WORK: &str = "The workflow files take too much work to read.";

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
    let text = std::str::from_utf8(bytes)
        .map_err(|_| by_github("The file is not UTF-8 text."))?
        .replace(BYTE_ORDER_MARK, "");
    let text = text.as_str();
    let too_many_values = || by_scope(TOO_MANY_VALUES);
    if !read.within_budget(LARGEST_WORKFLOWS_READ) {
        return Err(too_many_values());
    }
    let mut nodes = ExpandedNodes::default();
    count_reading_steps(text, &mut read.steps)?;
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
    steps: usize,
}

impl ExpandedSize {
    fn scalar(text: &str) -> Self {
        Self {
            nodes: 1,
            bytes: text.len(),
            ..Self::default()
        }
    }

    fn list() -> Self {
        Self {
            nodes: 1,
            nesting: 1,
            ..Self::default()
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
            steps: self.steps + other.steps,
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

fn count_reading_steps(text: &str, steps: &mut usize) -> Result<(), WorkflowUnread> {
    let one_byte_each = |character: char| if character.is_ascii() { character } else { '^' };
    let mut scanner = Scanner::new(text.chars().map(one_byte_each));
    let mut characters = text.chars();
    let (mut tokens, mut keys_from) = (0, vec![0]);
    scanner.fetch_next_token().map_err(yaml_error)?;
    loop {
        let start = scanner.mark().index();
        scanner.fetch_next_token().map_err(yaml_error)?;
        let length = scanner.mark().index() - start;
        if length == 0 {
            return Ok(());
        }
        tokens += 1;
        let depth = keys_from.len();
        let key_from = &mut keys_from[depth - 1];
        match first_of_token(&mut characters, length) {
            Some('[' | '{') => keys_from.push(tokens),
            Some(']' | '}') if depth > 1 => keys_from.truncate(depth - 1),
            Some(':') => {
                *steps += tokens - *key_from;
                *key_from = tokens;
            }
            _ => {}
        }
        *steps += depth / OPEN_LISTS_PER_STEP;
        if *steps > MAX_READING_STEPS {
            return Err(by_scope(TOO_MUCH_WORK));
        }
    }
}

fn first_of_token(characters: &mut Chars, length: usize) -> Option<char> {
    let mut token = characters.take(length);
    let first = loop {
        match token.next() {
            Some('#') => {
                token.find(|character| matches!(character, '\n' | '\r'));
            }
            Some(' ' | '\t' | '\n' | '\r') => {}
            first => break first,
        }
    };
    token.for_each(drop);
    first
}

#[derive(Default)]
struct ExpandedNodes {
    anchors: HashMap<usize, ExpandedSize>,
    open: Vec<OpenList>,
    total: ExpandedSize,
}

struct OpenList {
    anchor: usize,
    size: ExpandedSize,
    key_is_next: Option<bool>,
}

impl ExpandedNodes {
    fn add(&mut self, size: ExpandedSize) -> Result<(), WorkflowUnread> {
        self.check_place(size)?;
        match self.open.last_mut() {
            Some(open) => {
                open.size = open.size.holding(size);
                open.key_is_next = open.key_is_next.map(|key| !key);
            }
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
            .fold(self.total, |expanded, open| expanded.plus(open.size))
    }

    fn check_size(&self) -> Result<(), WorkflowUnread> {
        if !self.expanded().within_budget(1) {
            return Err(by_scope(TOO_MANY_VALUES));
        }
        Ok(())
    }

    fn check_place(&self, size: ExpandedSize) -> Result<(), WorkflowUnread> {
        if self.open.len() + size.nesting > MAX_WORKFLOW_NESTING {
            return Err(by_scope("The file nests values deeper than Scope reads."));
        }
        let is_key = self.open.last().and_then(|open| open.key_is_next);
        if size.nesting > 0 && is_key == Some(true) {
            return Err(by_github(UNREADABLE_KEY));
        }
        Ok(())
    }

    fn open_list(
        &mut self,
        anchor: usize,
        tag: Option<Tag>,
        key_is_next: Option<bool>,
    ) -> Result<(), WorkflowUnread> {
        let size = ExpandedSize::list().tagged(tag);
        self.check_place(size)?;
        self.open.push(OpenList {
            anchor,
            size,
            key_is_next,
        });
        self.check_size()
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
            Event::SequenceStart(anchor, tag) => self.open_list(anchor, tag, None),
            Event::MappingStart(anchor, tag) => self.open_list(anchor, tag, Some(true)),
            Event::SequenceEnd | Event::MappingEnd => match self.open.pop() {
                Some(OpenList { anchor, size, .. }) => {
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
            Err(by_github(UNREADABLE_KEY))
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
    fn the_workflow_files_of_a_project_share_a_reading_limit() {
        let steps = |text: &str| {
            let mut steps = 0;
            count_reading_steps(text, &mut steps).unwrap();
            steps
        };
        let list = format!("a: [{}]\n", "x, ".repeat(40));
        for entry in ["b: c", "? [b]\n: c", "? b\n# note\n: c"] {
            assert!(steps(&format!("{list}{entry}")) >= 80, "{entry}");
        }
        let job = format!("{list}b: c\n");
        assert!(steps(&job.repeat(20)) < 25 * steps(&job));
        assert!(steps(&nested(MAX_WORKFLOW_NESTING, "a, a")) > steps(&nested(1, "a, a")));
        assert_eq!(steps(&"- [a]\n".repeat(100)), 0);

        let text = r#"{"a": [1]}, "#.repeat(40);
        let after = |before: &str| steps(&format!("{before}\n{job}"));
        let plain = after("run: x");
        assert_eq!(after(&format!("run: |\n  {text}")), plain);
        assert_eq!(after(&format!("run: '{text}'")), plain);
        assert_eq!(after(&format!("run: x\n# {text}")), plain);
        assert_eq!(after("run: |\n  é é é é é"), plain);

        let mut read = ExpandedSize {
            steps: MAX_READING_STEPS - steps(&job),
            ..ExpandedSize::default()
        };
        assert!(parse_workflow(job.as_bytes(), &mut read).is_ok());
        assert_eq!(read.steps, MAX_READING_STEPS);
        for _ in 0..2 {
            let refused = parse_workflow(job.as_bytes(), &mut read);
            assert_eq!(refused, Err(by_scope(TOO_MUCH_WORK)));
        }
    }

    #[test]
    fn byte_order_marks_are_not_part_of_a_workflow() {
        assert_eq!(read("\u{feff}name: C\u{feff}I\n"), read("name: CI\n"));
    }

    #[test]
    fn a_list_used_as_a_key_is_refused_before_the_file_is_loaded() {
        let counted = |text: &str| ExpandedNodes::default().read_all(text);
        for text in ["{[a]: b}", "{a: b, {c: d}: e}", "a: &a [b]\nc: {*a : d}\n"] {
            assert_eq!(counted(text), Err(by_github(UNREADABLE_KEY)), "{text}");
        }
        assert_eq!(counted("a: &a b\n*a : [c]\nd: {e: [f], g: h}\n"), Ok(()));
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
