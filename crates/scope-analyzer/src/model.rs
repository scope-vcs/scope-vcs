pub use scope_domain::dependency_analysis::DependencyEdgeKind as EdgeKind;
use scope_domain::{
    dependency_analysis::{
        DEPENDENCY_ANALYZER_VERSION, GO_EXTRACTOR, GO_EXTRACTOR_VERSION, JS_TS_EXTRACTOR,
        PATH_REF_EXTRACTOR, PATH_REF_EXTRACTOR_VERSION, PYTHON_EXTRACTOR, PYTHON_EXTRACTOR_VERSION,
        RUST_EXTRACTOR, RUST_EXTRACTOR_VERSION,
    },
    dependency_graph::{DependencyRoot, sorted_roots},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    str::FromStr,
};

pub const MAX_NODES: usize = 100_000;
pub const MAX_EDGES: usize = 200_000;
pub const MAX_GAPS: usize = 20_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Language {
    Rust,
    JsTs,
    Python,
    Go,
    PathRefs,
}

impl Language {
    pub const ALL: [Self; 5] = [
        Self::Rust,
        Self::JsTs,
        Self::Python,
        Self::Go,
        Self::PathRefs,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::JsTs => "js-ts",
            Self::Python => "python",
            Self::Go => "go",
            Self::PathRefs => "path-refs",
        }
    }

    pub fn extractor(self) -> &'static str {
        match self {
            Self::Rust => RUST_EXTRACTOR,
            Self::JsTs => JS_TS_EXTRACTOR,
            Self::Python => PYTHON_EXTRACTOR,
            Self::Go => GO_EXTRACTOR,
            Self::PathRefs => PATH_REF_EXTRACTOR,
        }
    }

    pub fn extractor_version(self) -> &'static str {
        match self {
            Self::Rust => RUST_EXTRACTOR_VERSION,
            Self::JsTs => DEPENDENCY_ANALYZER_VERSION,
            Self::Python => PYTHON_EXTRACTOR_VERSION,
            Self::Go => GO_EXTRACTOR_VERSION,
            Self::PathRefs => PATH_REF_EXTRACTOR_VERSION,
        }
    }

    pub(crate) fn reads_snapshot(self) -> bool {
        self != Self::JsTs
    }
}

impl fmt::Display for Language {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for Language {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|language| language.as_str() == value)
            .ok_or_else(|| format!("unknown language: {value}"))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NodeKind {
    File,
    Package,
    External,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EdgePrecision {
    Heuristic,
    Confirmed,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct GraphNode {
    pub id: String,
    pub kind: NodeKind,
    pub label: String,
    pub path: Option<String>,
    pub language: Option<Language>,
}

impl GraphNode {
    pub fn file(path: &str) -> Self {
        Self {
            id: path.to_owned(),
            kind: NodeKind::File,
            label: path.rsplit('/').next().unwrap_or(path).to_owned(),
            path: Some(path.to_owned()),
            language: None,
        }
    }

    pub fn cargo_package(name: &str, manifest_path: &str) -> Self {
        Self {
            id: cargo_package_id(name),
            kind: NodeKind::Package,
            label: name.to_owned(),
            path: Some(manifest_path.to_owned()),
            language: Some(Language::Rust),
        }
    }

    pub fn cargo_external(name: &str) -> Self {
        Self {
            id: cargo_external_id(name),
            kind: NodeKind::External,
            label: name.to_owned(),
            path: None,
            language: Some(Language::Rust),
        }
    }

    pub fn package(id: String, label: &str, language: Language) -> Self {
        Self {
            id,
            kind: NodeKind::Package,
            label: label.to_owned(),
            path: None,
            language: Some(language),
        }
    }

    pub fn external(id: String, label: &str, language: Language) -> Self {
        Self {
            id,
            kind: NodeKind::External,
            label: label.to_owned(),
            path: None,
            language: Some(language),
        }
    }
}

pub fn cargo_package_id(name: &str) -> String {
    format!("cargo:{name}")
}

pub fn cargo_external_id(name: &str) -> String {
    format!("cargo-external:{name}")
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct GraphEdge {
    pub source: String,
    pub target: String,
    pub kind: EdgeKind,
    pub precision: EdgePrecision,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct AnalysisGap {
    pub path: String,
    pub reason: String,
}

impl AnalysisGap {
    pub fn new(path: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            reason: reason.into(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PolyglotOutput {
    pub analyzer_version: String,
    pub languages: Vec<Language>,
    pub analyzed_files: Vec<String>,
    pub unsupported_files: Vec<String>,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub gaps: Vec<AnalysisGap>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roots: Vec<DependencyRoot>,
}

#[derive(Default)]
pub(crate) struct GraphBuilder {
    analyzed_files: BTreeSet<String>,
    nodes: BTreeMap<String, GraphNode>,
    edges: BTreeMap<(String, String, EdgeKind), EdgePrecision>,
    gaps: BTreeSet<AnalysisGap>,
    roots: Vec<DependencyRoot>,
}

impl GraphBuilder {
    pub(crate) fn analyzed(&mut self, path: &str) {
        self.analyzed_files.insert(path.to_owned());
    }

    pub(crate) fn node(&mut self, node: GraphNode) -> String {
        let id = node.id.clone();
        self.nodes.entry(id.clone()).or_insert(node);
        id
    }

    pub(crate) fn edge(
        &mut self,
        source: &str,
        target: &str,
        kind: EdgeKind,
        precision: EdgePrecision,
    ) {
        let entry = self
            .edges
            .entry((source.to_owned(), target.to_owned(), kind))
            .or_insert(precision);
        *entry = (*entry).max(precision);
    }

    pub(crate) fn remaining_edges(&self) -> usize {
        MAX_EDGES.saturating_sub(self.edges.len())
    }

    pub(crate) fn gap(&mut self, path: impl Into<String>, reason: impl Into<String>) {
        self.gaps.insert(AnalysisGap::new(path, reason));
    }

    pub(crate) fn extend_gaps(&mut self, gaps: impl IntoIterator<Item = AnalysisGap>) {
        self.gaps.extend(gaps);
    }

    pub(crate) fn extend_roots(&mut self, roots: impl IntoIterator<Item = DependencyRoot>) {
        self.roots.extend(roots);
    }

    pub(crate) fn finish(
        self,
        analyzer_version: String,
        languages: Vec<Language>,
        mut unsupported_files: Vec<String>,
    ) -> PolyglotOutput {
        unsupported_files
            .retain(|path| !self.analyzed_files.contains(path) && !self.nodes.contains_key(path));
        let mut gaps: Vec<AnalysisGap> = self.gaps.into_iter().collect();
        let mut nodes: Vec<GraphNode> = self.nodes.into_values().collect();
        let mut edges: Vec<GraphEdge> = self
            .edges
            .into_iter()
            .map(|((source, target, kind), precision)| GraphEdge {
                source,
                target,
                kind,
                precision,
            })
            .collect();
        if let Some(gap) = truncate(&mut nodes, MAX_NODES, "nodes") {
            gaps.insert(0, gap);
        }
        if let Some(gap) = truncate(&mut edges, MAX_EDGES, "edges") {
            gaps.insert(0, gap);
        }
        if let Some(gap) = truncate(&mut gaps, MAX_GAPS - 1, "gaps") {
            gaps.insert(0, gap);
        }
        PolyglotOutput {
            analyzer_version,
            languages,
            analyzed_files: self.analyzed_files.into_iter().collect(),
            unsupported_files,
            nodes,
            edges,
            gaps,
            roots: sorted_roots(self.roots),
        }
    }
}

fn truncate<T>(items: &mut Vec<T>, limit: usize, label: &str) -> Option<AnalysisGap> {
    (items.len() > limit).then(|| {
        items.truncate(limit);
        AnalysisGap::new("", format!("Analysis {label} were truncated at {limit}."))
    })
}
