use super::{
    DependencyGraph, DependencyNodeCoverage, DependencyNodeKind,
    crossings::{CrossingRule, exposed, severity_rank},
};
use crate::{
    dependency_analysis::{
        DependencyAnalysisError, DependencyCrossingSeverity, DependencyFinding, DependencyGap,
        LabeledPath,
    },
    repo_config::RepoConfig,
    views::ViewId,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ViewSafeFlow {
    pub target_label: ViewId,
    pub edge_count: usize,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ViewClosureColumn {
    pub id: ViewId,
    pub name: String,
    pub anyone: bool,
    pub file_count: usize,
    pub broken_edge_count: usize,
    pub safe_flows: Vec<ViewSafeFlow>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ViewClosureCell {
    pub source_label: ViewId,
    pub target_label: ViewId,
    pub edge_count: usize,
    pub crossing: bool,
    pub exposed_views: Vec<ViewId>,
    pub severity: Option<DependencyCrossingSeverity>,
    pub sample_edges: Vec<DependencyFinding>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ViewClosureMatrix {
    pub commit_oid: String,
    pub views: Vec<ViewClosureColumn>,
    pub cells: Vec<ViewClosureCell>,
    pub total_confirmed_edges: usize,
    pub total_crossings: usize,
    pub analyzed_file_count: usize,
    pub unsupported_file_count: usize,
    pub languages: Vec<String>,
    pub gaps: Vec<DependencyGap>,
}

#[derive(Default)]
struct CellTally {
    edge_count: usize,
    exposed: u16,
}

impl DependencyGraph {
    pub fn view_closure_matrix(
        &self,
        config: &RepoConfig,
        max_samples_per_cell: usize,
    ) -> Result<ViewClosureMatrix, DependencyAnalysisError> {
        let views = config.views();
        let crossing = CrossingRule::new(views);
        let mut columns = views
            .iter()
            .map(|definition| ViewClosureColumn {
                id: definition.id.clone(),
                name: definition.name.clone(),
                anyone: views.is_anyone(&definition.id),
                file_count: 0,
                broken_edge_count: 0,
                safe_flows: Vec::new(),
            })
            .collect::<Vec<_>>();
        let view_masks = columns
            .iter()
            .map(|column| views.view_mask(&column.id))
            .collect::<Vec<_>>();
        let mut analyzed_file_count = 0;
        let mut unsupported_file_count = 0;
        let mut languages = BTreeSet::new();
        for node in &self.nodes {
            if node.kind != DependencyNodeKind::File {
                continue;
            }
            match node.coverage {
                DependencyNodeCoverage::Analyzed => {
                    analyzed_file_count += 1;
                    if let Some(language) = node.language.as_deref() {
                        languages.insert(language.to_string());
                    }
                }
                DependencyNodeCoverage::Unsupported => {
                    unsupported_file_count += 1;
                }
                DependencyNodeCoverage::Package | DependencyNodeCoverage::External => {}
            }
            let labeled = LabeledPath::new(config, &node.key)?;
            for (column, mask) in columns.iter_mut().zip(&view_masks) {
                if labeled.readers & mask != 0 {
                    column.file_count += 1;
                }
            }
        }
        let position = columns
            .iter()
            .enumerate()
            .map(|(index, column)| (&column.id, index))
            .collect::<HashMap<_, _>>();
        let (pairs, labels) = self.labeled_pairs(config)?;
        let cell = |source: usize, target: usize| {
            Some(
                position.get(&labels[source].label)? * columns.len()
                    + position.get(&labels[target].label)?,
            )
        };
        let mut tallies = (0..columns.len() * columns.len())
            .map(|_| CellTally::default())
            .collect::<Vec<_>>();
        let mut total_confirmed_edges = 0;
        let mut total_crossings = 0;
        let mut broken_counts = vec![0usize; columns.len()];
        let mut safe_flow_counts = vec![vec![0usize; columns.len()]; columns.len()];
        pairs.for_each_source(|source, targets| {
            let source = pairs.class(source);
            let Some(&source_col) = position.get(&labels[source].label) else {
                return;
            };
            for target in targets {
                let Some(&target_col) = position.get(&labels[target.class].label) else {
                    continue;
                };
                let index = source_col * columns.len() + target_col;
                total_confirmed_edges += target.count;
                tallies[index].edge_count += target.count;
                let exposed = exposed(&labels[source], &labels[target.class]);
                if exposed != 0 {
                    total_crossings += target.count;
                    tallies[index].exposed |= exposed;
                    for (count, mask) in broken_counts.iter_mut().zip(&view_masks) {
                        if exposed & mask != 0 {
                            *count += target.count;
                        }
                    }
                }
                let safe_readers = labels[source].readers & labels[target.class].readers;
                if safe_readers != 0 {
                    for (col_idx, mask) in view_masks.iter().enumerate() {
                        if safe_readers & mask != 0
                            && target_col != col_idx
                            && (source_col == col_idx || source_col != target_col)
                        {
                            safe_flow_counts[col_idx][target_col] += target.count;
                        }
                    }
                }
            }
        });
        let mut samples = pairs.sampled(
            tallies.len() * 2,
            max_samples_per_cell,
            |source, target, _| {
                let severity = crossing.severity(&labels[source], &labels[target])?;
                Some(cell(source, target)? * 2 + severity_rank(severity))
            },
        );
        let cells = tallies
            .into_iter()
            .enumerate()
            .map(|(index, tally)| {
                let mut sampled = std::mem::take(&mut samples[index * 2]);
                sampled.append(&mut samples[index * 2 + 1]);
                sampled.truncate(max_samples_per_cell);
                let crossing_cell = tally.exposed != 0;
                ViewClosureCell {
                    source_label: columns[index / columns.len()].id.clone(),
                    target_label: columns[index % columns.len()].id.clone(),
                    edge_count: tally.edge_count,
                    crossing: crossing_cell,
                    exposed_views: views
                        .views_in_mask(tally.exposed)
                        .into_iter()
                        .cloned()
                        .collect(),
                    severity: crossing_cell.then(|| crossing.severity_of_mask(tally.exposed)),
                    sample_edges: sampled
                        .into_iter()
                        .map(|(source, target)| {
                            crossing.finding(
                                &pairs,
                                (source, &labels[pairs.class(source)]),
                                (target, &labels[pairs.class(target)]),
                            )
                        })
                        .collect(),
                }
            })
            .collect();
        drop(position);
        let column_ids = columns
            .iter()
            .map(|column| column.id.clone())
            .collect::<Vec<_>>();
        for ((column, broken_edge_count), target_counts) in
            columns.iter_mut().zip(broken_counts).zip(safe_flow_counts)
        {
            column.broken_edge_count = broken_edge_count;
            column.safe_flows = column_ids
                .iter()
                .zip(target_counts)
                .filter(|(_, edge_count)| *edge_count > 0)
                .map(|(target_label, edge_count)| ViewSafeFlow {
                    target_label: target_label.clone(),
                    edge_count,
                })
                .collect();
        }
        Ok(ViewClosureMatrix {
            commit_oid: self.commit_oid.clone(),
            views: columns,
            cells,
            total_confirmed_edges,
            total_crossings,
            analyzed_file_count,
            unsupported_file_count,
            languages: languages.into_iter().collect(),
            gaps: self.gaps.clone(),
        })
    }
}
