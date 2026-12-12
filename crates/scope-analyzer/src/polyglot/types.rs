pub(crate) use crate::model::{EdgeKind, EdgePrecision, NodeKind};
use std::collections::BTreeSet;

const MAX_GAP_REASON_CHARS: usize = 1_000;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct AdapterNode {
    pub(crate) kind: NodeKind,
    pub(crate) key: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct AdapterEdge {
    pub(crate) source_kind: NodeKind,
    pub(crate) source_key: String,
    pub(crate) target_kind: NodeKind,
    pub(crate) target_key: String,
    pub(crate) kind: EdgeKind,
    pub(crate) precision: EdgePrecision,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct AdapterGap {
    pub(crate) path: String,
    pub(crate) reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct AdapterEntry {
    pub(crate) path: String,
    pub(crate) source: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AdapterInputFile {
    pub(crate) path: String,
    pub(crate) content: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AdapterResult {
    pub(crate) nodes: BTreeSet<AdapterNode>,
    pub(crate) edges: BTreeSet<AdapterEdge>,
    pub(crate) gaps: BTreeSet<AdapterGap>,
    pub(crate) analyzed_files: BTreeSet<String>,
    pub(crate) entries: BTreeSet<AdapterEntry>,
    edge_budget: usize,
    edge_budget_exhausted: bool,
}

pub(crate) const EDGE_BUDGET_EXHAUSTED: &str =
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

    pub(crate) fn edge_budget_exhausted(&self) -> bool {
        self.edge_budget_exhausted
    }

    pub(crate) fn analyzed(&mut self, path: &str) {
        self.analyzed_files.insert(path.to_owned());
        self.node(NodeKind::File, path);
    }

    pub(crate) fn node(&mut self, kind: NodeKind, key: &str) {
        self.nodes.insert(AdapterNode {
            kind,
            key: key.to_owned(),
        });
    }

    pub(crate) fn edge(
        &mut self,
        source: (NodeKind, &str),
        target: (NodeKind, &str),
        kind: EdgeKind,
        precision: EdgePrecision,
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
        self.analyzed(&file.path);
        Some(content)
    }
}
