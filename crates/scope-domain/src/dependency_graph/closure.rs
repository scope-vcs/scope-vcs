use super::{
    DependencyGraph,
    crossings::{CrossingRule, exposed, severity_rank},
};
use crate::{
    dependency_analysis::{DependencyAnalysisError, DependencyCrossingSeverity, DependencyFinding},
    repo_config::RepoConfig,
    views::ViewId,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ViewClosureColumn {
    pub id: ViewId,
    pub name: String,
    pub anyone: bool,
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
        let columns = views
            .iter()
            .map(|definition| ViewClosureColumn {
                id: definition.id.clone(),
                name: definition.name.clone(),
                anyone: views.is_anyone(&definition.id),
            })
            .collect::<Vec<_>>();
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
        pairs.for_each_source(|source, targets| {
            let source = pairs.class(source);
            for target in targets {
                let Some(index) = cell(source, target.class) else {
                    continue;
                };
                total_confirmed_edges += target.count;
                tallies[index].edge_count += target.count;
                let exposed = exposed(&labels[source], &labels[target.class]);
                if exposed != 0 {
                    total_crossings += target.count;
                    tallies[index].exposed |= exposed;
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
        Ok(ViewClosureMatrix {
            commit_oid: self.commit_oid.clone(),
            views: columns,
            cells,
            total_confirmed_edges,
            total_crossings,
        })
    }
}
