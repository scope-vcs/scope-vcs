use crate::{
    paths::{extension, file_name, join, parent_directory},
    types::{
        AdapterEdgeKind, AdapterEdgePrecision, AdapterInputFile, AdapterLanguage, AdapterNodeKind,
        AdapterResult,
    },
};
use std::collections::BTreeSet;

pub(crate) const MAX_SCANNED_BYTES: usize = 512 * 1024;
pub(crate) const MAX_REFERENCES_PER_FILE: usize = 512;
const MAX_TOKEN_BYTES: usize = 1024;

const LOCKFILES: &[&str] = &[
    "Cargo.lock",
    "Pipfile.lock",
    "bun.lock",
    "composer.lock",
    "deno.lock",
    "npm-shrinkwrap.json",
    "package-lock.json",
    "pnpm-lock.yaml",
    "poetry.lock",
    "uv.lock",
    "yarn.lock",
];

const SCANNED_EXTENSIONS: &[&str] = &[
    "bash",
    "css",
    "dockerfile",
    "htm",
    "html",
    "json",
    "mk",
    "scss",
    "sh",
    "toml",
    "yaml",
    "yml",
    "zsh",
];

const TOKEN_DELIMITERS: &[char] = &[
    '"', '\'', '`', '(', ')', ',', ';', '=', '<', '>', '[', ']', '{', '}', '|', '&',
];

pub fn scans_path_references(path: &str) -> bool {
    let name = file_name(path);
    if LOCKFILES.contains(&name) {
        return false;
    }
    name.starts_with("Dockerfile")
        || name.starts_with("Containerfile")
        || matches!(name, "Makefile" | "makefile" | "GNUmakefile")
        || SCANNED_EXTENSIONS.contains(&extension(name).as_str())
}

pub fn analyze_path_references(
    files: &[AdapterInputFile],
    tracked_paths: &BTreeSet<String>,
    edge_budget: usize,
) -> AdapterResult {
    let mut result = AdapterResult::with_edge_budget(edge_budget);
    for file in files
        .iter()
        .filter(|file| scans_path_references(&file.path))
    {
        if result.edge_budget_exhausted() {
            break;
        }
        let Some(content) = result.source(file, AdapterLanguage::Config, MAX_SCANNED_BYTES) else {
            continue;
        };
        let directory = parent_directory(&file.path);
        let mut references = BTreeSet::new();
        for token in candidate_tokens(content) {
            let Some(target) = resolve(directory, token, tracked_paths) else {
                continue;
            };
            if target == file.path || references.contains(&target) {
                continue;
            }
            if references.len() == MAX_REFERENCES_PER_FILE {
                result.gap(
                    &file.path,
                    format!("path references exceed the {MAX_REFERENCES_PER_FILE} per-file limit"),
                );
                break;
            }
            references.insert(target);
        }
        for target in references {
            if result.edge_budget_exhausted() {
                break;
            }
            result.edge(
                (AdapterNodeKind::File, &file.path),
                (AdapterNodeKind::File, &target),
                AdapterEdgeKind::ConfigReference,
                AdapterEdgePrecision::Heuristic,
            );
        }
    }
    result
}

fn candidate_tokens(content: &str) -> impl Iterator<Item = &str> {
    quoted_spans(content)
        .chain(content.split(|character: char| {
            character.is_whitespace() || TOKEN_DELIMITERS.contains(&character)
        }))
        .filter_map(clean_token)
}

fn quoted_spans(content: &str) -> impl Iterator<Item = &str> {
    content.lines().flat_map(|line| {
        let mut rest = line;
        std::iter::from_fn(move || {
            loop {
                let start = rest.find(['"', '\'', '`'])?;
                let quote = rest[start..].chars().next()?;
                let after = &rest[start + 1..];
                let Some(length) = after.find(quote) else {
                    rest = after;
                    continue;
                };
                rest = &after[length + 1..];
                return Some(&after[..length]);
            }
        })
    })
}

fn clean_token(token: &str) -> Option<&str> {
    let token = token
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .trim()
        .trim_end_matches([',', ';', ':']);
    let plausible = !token.is_empty()
        && token.len() <= MAX_TOKEN_BYTES
        && token.contains(['/', '.'])
        && token
            .chars()
            .any(|character| character != '.' && character != '/')
        && !token.starts_with(['/', '~', '-'])
        && !token.contains("://")
        && !token.contains(['$', '*', '\\', '%']);
    plausible.then_some(token)
}

fn resolve(directory: &str, token: &str, tracked_paths: &BTreeSet<String>) -> Option<String> {
    [join(directory, token), join("", token)]
        .into_iter()
        .flatten()
        .find(|candidate| !candidate.is_empty() && tracked_paths.contains(candidate))
}
