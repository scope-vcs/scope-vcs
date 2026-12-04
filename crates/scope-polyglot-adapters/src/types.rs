use std::collections::BTreeSet;

const MAX_GAP_REASON_CHARS: usize = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AdapterNodeKind {
    File,
    Package,
    External,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AdapterEdgePrecision {
    Confirmed,
    Heuristic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AdapterEdgeKind {
    Import,
    PackageMember,
    ConfigReference,
    ManifestDependency,
    Include,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AdapterLanguage {
    Config,
    Go,
    Python,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AdapterNode {
    pub kind: AdapterNodeKind,
    pub key: String,
    pub language: AdapterLanguage,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AdapterEdge {
    pub source_kind: AdapterNodeKind,
    pub source_key: String,
    pub target_kind: AdapterNodeKind,
    pub target_key: String,
    pub kind: AdapterEdgeKind,
    pub precision: AdapterEdgePrecision,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AdapterGap {
    pub path: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AdapterEntry {
    pub path: String,
    pub source: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterInputFile {
    pub path: String,
    pub content: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterResult {
    pub nodes: BTreeSet<AdapterNode>,
    pub edges: BTreeSet<AdapterEdge>,
    pub gaps: BTreeSet<AdapterGap>,
    pub analyzed_files: BTreeSet<String>,
    pub entries: BTreeSet<AdapterEntry>,
    edge_budget: usize,
    edge_budget_exhausted: bool,
}

pub const MAX_ADAPTER_EDGES: usize = 200_000;
pub const EDGE_BUDGET_EXHAUSTED: &str =
    "Dependency edge analysis budget was exhausted; remaining dependencies were not analyzed.";
pub(crate) const MAX_SOURCE_BYTES: usize = 2 * 1024 * 1024;

impl AdapterResult {
    pub(crate) fn with_edge_budget(edge_budget: usize) -> Self {
        Self {
            nodes: BTreeSet::new(),
            edges: BTreeSet::new(),
            gaps: BTreeSet::new(),
            analyzed_files: BTreeSet::new(),
            entries: BTreeSet::new(),
            edge_budget,
            edge_budget_exhausted: false,
        }
    }

    pub fn edge_budget_exhausted(&self) -> bool {
        self.edge_budget_exhausted
    }

    pub(crate) fn analyzed(&mut self, path: &str, language: AdapterLanguage) {
        self.analyzed_files.insert(path.to_owned());
        self.node(AdapterNodeKind::File, path, language);
    }

    pub(crate) fn node(&mut self, kind: AdapterNodeKind, key: &str, language: AdapterLanguage) {
        self.nodes.insert(AdapterNode {
            kind,
            key: key.to_owned(),
            language,
        });
    }

    pub(crate) fn edge(
        &mut self,
        source: (AdapterNodeKind, &str),
        target: (AdapterNodeKind, &str),
        kind: AdapterEdgeKind,
        precision: AdapterEdgePrecision,
    ) {
        let edge = AdapterEdge {
            source_kind: source.0,
            source_key: source.1.to_owned(),
            target_kind: target.0,
            target_key: target.1.to_owned(),
            kind,
            precision,
        };
        if self.edges.contains(&edge) {
            return;
        }
        if self.edges.len() >= self.edge_budget {
            if !self.edge_budget_exhausted {
                self.edge_budget_exhausted = true;
                self.gap("", EDGE_BUDGET_EXHAUSTED);
            }
            return;
        }
        self.edges.insert(edge);
    }

    pub(crate) fn entry(&mut self, path: &str, source: &'static str) {
        self.entries.insert(AdapterEntry {
            path: path.to_owned(),
            source,
        });
    }

    pub(crate) fn gap(&mut self, path: &str, reason: impl Into<String>) {
        let mut reason = reason.into();
        if let Some((end, _)) = reason.char_indices().nth(MAX_GAP_REASON_CHARS) {
            reason.truncate(end);
            reason.push_str("...");
        }
        self.gaps.insert(AdapterGap {
            path: path.to_owned(),
            reason,
        });
    }

    pub(crate) fn source<'a>(
        &mut self,
        file: &'a AdapterInputFile,
        language: AdapterLanguage,
        max_bytes: usize,
    ) -> Option<&'a str> {
        let Some(content) = file.content.as_deref() else {
            self.gap(&file.path, "source content is not materialized");
            return None;
        };
        if content.len() > max_bytes {
            self.gap(
                &file.path,
                format!("source exceeds the {max_bytes} byte analysis limit"),
            );
            return None;
        }
        self.analyzed(&file.path, language);
        Some(content)
    }
}
