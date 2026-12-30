use super::{DependencyGraph, DependencyNodeCoverage, DependencyNodeKind};
use crate::dependency_analysis::DependencyEdgeKind;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

const GENERATED_OR_VENDORED_SEGMENTS: &[&str] = &[
    "vendor",
    "vendored",
    "dist",
    "build",
    "generated",
    ".next",
    "node_modules",
];
const GENERATED_OR_VENDORED_SUFFIXES: &[&str] = &[".min.js", ".min.mjs", ".d.ts"];
const GENERATED_OR_VENDORED_MARKERS: &[&str] = &[".generated.", ".gen."];
pub const MAX_WITNESS_NODES: usize = 6;
const MAX_GAP_SUMMARY_DETAIL_CHARS: usize = 140;

fn bounded_text(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_string(),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DependencyRootKind {
    PackageEntry,
    FrameworkRoute,
    Test,
    Script,
    Workflow,
    Configured,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub struct DependencyRoot {
    pub path: String,
    pub kind: DependencyRootKind,
    pub source: String,
}

impl DependencyRoot {
    pub fn new(
        path: impl Into<String>,
        kind: DependencyRootKind,
        source: impl Into<String>,
    ) -> Self {
        Self {
            path: path.into(),
            kind,
            source: source.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReachabilityProfile {
    Production,
    All,
}

impl ReachabilityProfile {
    fn follows(self, edge: DependencyEdgeKind) -> bool {
        match self {
            Self::All => true,
            Self::Production => !edge.is_test_only(),
        }
    }

    pub fn includes(self, kind: DependencyRootKind) -> bool {
        match self {
            Self::All => true,
            Self::Production => match kind {
                DependencyRootKind::PackageEntry
                | DependencyRootKind::FrameworkRoute
                | DependencyRootKind::Configured => true,
                DependencyRootKind::Test
                | DependencyRootKind::Script
                | DependencyRootKind::Workflow => false,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileReachabilityStatus {
    Reachable,
    NoKnownReferences,
    UnknownDueToGaps,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FileReachabilityEntry {
    pub path: String,
    pub status: FileReachabilityStatus,
    pub witness_path: Vec<String>,
    #[serde(default)]
    pub witness_omitted_count: usize,
    pub root: Option<DependencyRoot>,
    pub reasons: Vec<String>,
    pub excluded_generated_or_vendored: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RepositoryReachability {
    pub commit_oid: String,
    pub profile: ReachabilityProfile,
    pub roots: Vec<DependencyRoot>,
    pub entries: Vec<FileReachabilityEntry>,
    pub reachable_count: usize,
    pub no_known_references_count: usize,
    pub unknown_count: usize,
}

impl RepositoryReachability {
    pub fn entry(&self, path: &str) -> Option<&FileReachabilityEntry> {
        self.entries
            .binary_search_by(|entry| entry.path.as_str().cmp(path))
            .ok()
            .map(|index| &self.entries[index])
    }

    pub fn for_file(mut self, path: &str) -> Self {
        self.entries.retain(|entry| entry.path == path);
        let root = self.entries.first().and_then(|entry| entry.root.as_ref());
        self.roots.retain(|candidate| Some(candidate) == root);
        self
    }
}

pub fn is_generated_or_vendored_path(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    GENERATED_OR_VENDORED_SUFFIXES
        .iter()
        .any(|suffix| name.ends_with(suffix))
        || GENERATED_OR_VENDORED_MARKERS
            .iter()
            .any(|marker| name.contains(marker))
        || path
            .split('/')
            .rev()
            .skip(1)
            .any(|segment| GENERATED_OR_VENDORED_SEGMENTS.contains(&segment))
}

struct Traversal {
    parent: Vec<Option<usize>>,
    origin: Vec<Option<usize>>,
    depth: Vec<usize>,
}

impl DependencyGraph {
    pub fn compute_reachability(
        &self,
        roots: &[DependencyRoot],
        profile: ReachabilityProfile,
    ) -> RepositoryReachability {
        let mut selected = roots
            .iter()
            .filter(|root| {
                profile.includes(root.kind)
                    && self
                        .node_index(DependencyNodeKind::File, &root.path)
                        .is_some()
            })
            .cloned()
            .collect::<Vec<_>>();
        selected.sort();
        selected.dedup();
        let traversal = self.traverse_from(&selected, profile);
        let gap_reason = self.gap_summary();
        let mut entries = Vec::new();
        let (mut reachable_count, mut no_known_references_count, mut unknown_count) = (0, 0, 0);
        for (index, node) in self.nodes.iter().enumerate() {
            if node.kind != DependencyNodeKind::File {
                continue;
            }
            let entry = match traversal.origin[index] {
                Some(root) => {
                    reachable_count += 1;
                    FileReachabilityEntry {
                        path: node.key.clone(),
                        status: FileReachabilityStatus::Reachable,
                        witness_path: self.witness_path(
                            &traversal.parent,
                            index,
                            &selected[root].path,
                        ),
                        witness_omitted_count: (traversal.depth[index] + 1)
                            .saturating_sub(MAX_WITNESS_NODES),
                        root: Some(selected[root].clone()),
                        reasons: Vec::new(),
                        excluded_generated_or_vendored: false,
                    }
                }
                None => {
                    let excluded = is_generated_or_vendored_path(&node.key);
                    let mut reasons = Vec::new();
                    if excluded {
                        reasons.push("generated or vendored file excluded".to_string());
                    }
                    if node.coverage != DependencyNodeCoverage::Analyzed {
                        reasons.push("file language or content not analyzed".to_string());
                    }
                    if selected.is_empty() {
                        reasons.push("no entry roots detected for this profile".to_string());
                    }
                    if let Some(reason) = &gap_reason {
                        reasons.push(reason.clone());
                    }
                    let status = if reasons.is_empty() {
                        no_known_references_count += 1;
                        FileReachabilityStatus::NoKnownReferences
                    } else {
                        unknown_count += 1;
                        FileReachabilityStatus::UnknownDueToGaps
                    };
                    FileReachabilityEntry {
                        path: node.key.clone(),
                        status,
                        witness_path: Vec::new(),
                        witness_omitted_count: 0,
                        root: None,
                        reasons,
                        excluded_generated_or_vendored: excluded,
                    }
                }
            };
            entries.push(entry);
        }
        RepositoryReachability {
            commit_oid: self.commit_oid.clone(),
            profile,
            roots: selected,
            entries,
            reachable_count,
            no_known_references_count,
            unknown_count,
        }
    }

    fn traverse_from(&self, roots: &[DependencyRoot], profile: ReachabilityProfile) -> Traversal {
        let mut traversal = Traversal {
            parent: vec![None; self.nodes.len()],
            origin: vec![None; self.nodes.len()],
            depth: vec![0; self.nodes.len()],
        };
        let mut queue = VecDeque::new();
        for (root_index, root) in roots.iter().enumerate() {
            let Some(node) = self.node_index(DependencyNodeKind::File, &root.path) else {
                continue;
            };
            if traversal.origin[node].is_none() {
                traversal.origin[node] = Some(root_index);
                queue.push_back(node);
            }
        }
        while let Some(node) = queue.pop_front() {
            for edge in self.forward_range(node) {
                if !profile.follows(self.forward_kinds[edge]) {
                    continue;
                }
                let target = self.forward_targets[edge] as usize;
                if traversal.origin[target].is_none() {
                    traversal.origin[target] = traversal.origin[node];
                    traversal.parent[target] = Some(node);
                    traversal.depth[target] = traversal.depth[node] + 1;
                    queue.push_back(target);
                }
            }
        }
        traversal
    }

    fn witness_path(&self, parent: &[Option<usize>], node: usize, root: &str) -> Vec<String> {
        let mut path = vec![self.nodes[node].key.clone()];
        let mut current = node;
        while let Some(previous) = parent[current] {
            if path.len() == MAX_WITNESS_NODES - 1 {
                if parent[previous].is_some() {
                    path.push(root.to_string());
                } else {
                    path.push(self.nodes[previous].key.clone());
                }
                break;
            }
            path.push(self.nodes[previous].key.clone());
            current = previous;
        }
        path.reverse();
        path
    }

    fn gap_summary(&self) -> Option<String> {
        let first = self.gaps.first()?;
        let more = self.gaps.len() - 1;
        let suffix = if more == 0 {
            String::new()
        } else {
            format!(" and {more} more")
        };
        let detail = bounded_text(
            &format!("{}: {}", first.path, first.reason),
            MAX_GAP_SUMMARY_DETAIL_CHARS,
        );
        Some(format!("analysis has coverage gaps: {detail}{suffix}"))
    }
}
