use super::{DependencyEdgePrecision, DependencyGraph, DependencyNodeKind};
use crate::dependency_analysis::DependencyEdgeKind;
use std::{cmp::Reverse, collections::BinaryHeap, collections::HashMap};

pub(super) type Presence = u8;
const PACKAGE_SHIFT: u32 = 4;
const MAX_PAIRED_GRAPHS: usize = PACKAGE_SHIFT as usize;

pub(super) fn present_in(presence: Presence) -> Presence {
    presence & ((1 << PACKAGE_SHIFT) - 1)
}

pub(super) fn via_package_in(presence: Presence) -> Presence {
    presence >> PACKAGE_SHIFT
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct TargetTally {
    pub(super) class: usize,
    pub(super) presence: Presence,
    pub(super) count: usize,
}

pub(super) struct FilePairs<'a> {
    paths: Vec<&'a str>,
    classes: Vec<usize>,
    graphs: Vec<GraphPairs>,
    groups: Vec<MemberGroup>,
    group_of: Vec<Option<usize>>,
}

struct GraphPairs {
    direct: Vec<Vec<usize>>,
    packages: Vec<Vec<usize>>,
    package_groups: HashMap<usize, Vec<usize>>,
}

struct MemberGroup {
    class: usize,
    members: Vec<usize>,
}

struct SourceTargets {
    epoch: u32,
    stamps: Vec<u32>,
    presences: Vec<Presence>,
    groups: Vec<usize>,
    explicit: Vec<(usize, Presence)>,
}

impl<'a> FilePairs<'a> {
    pub(super) fn new<E>(
        graphs: &[&'a DependencyGraph],
        mut classify: impl FnMut(&str) -> Result<usize, E>,
    ) -> Result<Self, E> {
        assert!(graphs.len() <= MAX_PAIRED_GRAPHS);
        let mut paths = graphs
            .iter()
            .flat_map(|graph| graph.nodes.iter())
            .filter(|node| node.kind == DependencyNodeKind::File)
            .map(|node| node.key.as_str())
            .collect::<Vec<_>>();
        paths.sort_unstable();
        paths.dedup();
        let classes = paths
            .iter()
            .map(|path| classify(path))
            .collect::<Result<Vec<_>, _>>()?;
        let mut memberships = vec![vec![Vec::new(); graphs.len()]; paths.len()];
        let mut graph_pairs = graphs
            .iter()
            .enumerate()
            .map(|(index, graph)| GraphPairs::new(graph, &paths, index, &mut memberships))
            .collect::<Vec<_>>();
        let mut group_keys = HashMap::new();
        let mut groups = Vec::<MemberGroup>::new();
        let mut group_of = vec![None; paths.len()];
        for (path, membership) in memberships.into_iter().enumerate() {
            if membership.iter().all(Vec::is_empty) {
                continue;
            }
            let group = *group_keys
                .entry((classes[path], membership))
                .or_insert_with(|| {
                    groups.push(MemberGroup {
                        class: classes[path],
                        members: Vec::new(),
                    });
                    groups.len() - 1
                });
            groups[group].members.push(path);
            group_of[path] = Some(group);
        }
        for ((_, membership), group) in group_keys {
            for (graph, packages) in graph_pairs.iter_mut().zip(membership) {
                for package in packages {
                    graph.package_groups.entry(package).or_default().push(group);
                }
            }
        }
        Ok(Self {
            paths,
            classes,
            graphs: graph_pairs,
            groups,
            group_of,
        })
    }

    pub(super) fn path(&self, path: usize) -> &'a str {
        self.paths[path]
    }

    pub(super) fn class(&self, path: usize) -> usize {
        self.classes[path]
    }

    pub(super) fn for_each_source(&self, mut visit: impl FnMut(usize, &[TargetTally])) {
        let mut targets = SourceTargets::new(self.groups.len());
        let mut tallies = Vec::<(usize, Presence, isize)>::new();
        for source in 0..self.paths.len() {
            self.collect_targets(source, &mut targets);
            tallies.clear();
            let mut add = |class: usize, presence: Presence, delta: isize| match tallies
                .iter_mut()
                .find(|tally| tally.0 == class && tally.1 == presence)
            {
                Some(tally) => tally.2 += delta,
                None => tallies.push((class, presence, delta)),
            };
            for &group in &targets.groups {
                add(
                    self.groups[group].class,
                    targets.presences[group],
                    self.groups[group].members.len() as isize,
                );
            }
            let package_presence = |path: usize| targets.package_presence(self.group_of[path]);
            if let Some(presence) = package_presence(source) {
                add(self.classes[source], presence, -1);
            }
            for &(target, presence) in &targets.explicit {
                if target != source
                    && let Some(package) = package_presence(target)
                {
                    add(self.classes[target], package, -1);
                }
                add(self.classes[target], presence, 1);
            }
            let found = tallies
                .iter()
                .filter(|tally| tally.2 > 0)
                .map(|&(class, presence, count)| TargetTally {
                    class,
                    presence,
                    count: count as usize,
                })
                .collect::<Vec<_>>();
            if !found.is_empty() {
                visit(source, &found);
            }
        }
    }

    pub(super) fn sampled(
        &self,
        buckets: usize,
        limit: usize,
        bucket: impl Fn(usize, usize, Presence) -> Option<usize>,
    ) -> Vec<Vec<(usize, usize)>> {
        let mut limits = vec![limit; buckets];
        let mut found = vec![Vec::new(); buckets];
        self.sample(bucket, &mut limits, |chosen, source, target| {
            found[chosen].push((source, target));
        });
        found
    }

    fn sample(
        &self,
        bucket: impl Fn(usize, usize, Presence) -> Option<usize>,
        limits: &mut [usize],
        mut visit: impl FnMut(usize, usize, usize),
    ) {
        let mut targets = SourceTargets::new(self.groups.len());
        let mut streams = HashMap::<usize, Vec<&[usize]>>::new();
        let mut explicit = HashMap::<usize, Vec<usize>>::new();
        for source in 0..self.paths.len() {
            if limits.iter().all(|limit| *limit == 0) {
                return;
            }
            self.collect_targets(source, &mut targets);
            streams.clear();
            explicit.clear();
            let source_class = self.classes[source];
            for &group in &targets.groups {
                let members = &self.groups[group];
                if let Some(selected) =
                    bucket(source_class, members.class, targets.presences[group])
                    && limits[selected] > 0
                {
                    streams.entry(selected).or_default().push(&members.members);
                }
            }
            for &(target, presence) in &targets.explicit {
                if let Some(selected) = bucket(source_class, self.classes[target], presence)
                    && limits[selected] > 0
                {
                    explicit.entry(selected).or_default().push(target);
                }
            }
            let mut selected = streams
                .keys()
                .chain(explicit.keys())
                .copied()
                .collect::<Vec<_>>();
            selected.sort_unstable();
            selected.dedup();
            for chosen in selected {
                let mut lists = streams.remove(&chosen).unwrap_or_default();
                let direct = explicit.remove(&chosen).unwrap_or_default();
                lists.push(&direct);
                let skip = |target: &usize| {
                    *target == source
                        || targets
                            .explicit
                            .binary_search_by_key(target, |entry| entry.0)
                            .is_ok()
                };
                let direct_list = lists.len() - 1;
                let mut heap = lists
                    .iter()
                    .enumerate()
                    .filter_map(|(list, members)| {
                        members.first().map(|first| Reverse((*first, list, 0)))
                    })
                    .collect::<BinaryHeap<_>>();
                while limits[chosen] > 0
                    && let Some(Reverse((target, list, position))) = heap.pop()
                {
                    if let Some(next) = lists[list].get(position + 1) {
                        heap.push(Reverse((*next, list, position + 1)));
                    }
                    if list != direct_list && skip(&target) {
                        continue;
                    }
                    limits[chosen] -= 1;
                    visit(chosen, source, target);
                }
            }
        }
    }

    fn collect_targets(&self, source: usize, targets: &mut SourceTargets) {
        targets.epoch += 1;
        targets.groups.clear();
        targets.explicit.clear();
        for (index, graph) in self.graphs.iter().enumerate() {
            let presence = 1 << index;
            for package in &graph.packages[source] {
                for &group in graph.package_groups.get(package).into_iter().flatten() {
                    if targets.stamps[group] != targets.epoch {
                        targets.stamps[group] = targets.epoch;
                        targets.presences[group] = 0;
                        targets.groups.push(group);
                    }
                    targets.presences[group] |= presence | (presence << PACKAGE_SHIFT);
                }
            }
            targets.explicit.extend(
                graph.direct[source]
                    .iter()
                    .map(|target| (*target, presence)),
            );
        }
        targets.explicit.sort_unstable();
        targets.explicit.dedup_by(|next, kept| {
            let same = next.0 == kept.0;
            if same {
                kept.1 |= next.1;
            }
            same
        });
        for index in 0..targets.explicit.len() {
            let target = targets.explicit[index].0;
            if target != source {
                targets.explicit[index].1 |=
                    targets.package_presence(self.group_of[target]).unwrap_or(0);
            }
        }
    }
}

impl GraphPairs {
    fn new(
        graph: &DependencyGraph,
        paths: &[&str],
        index: usize,
        memberships: &mut [Vec<Vec<usize>>],
    ) -> Self {
        let path_of = graph
            .nodes
            .iter()
            .map(|node| {
                (node.kind == DependencyNodeKind::File)
                    .then(|| paths.binary_search(&node.key.as_str()).ok())
                    .flatten()
            })
            .collect::<Vec<_>>();
        let mut direct = vec![Vec::new(); paths.len()];
        let mut packages = vec![Vec::new(); paths.len()];
        for (node, kind) in graph.nodes.iter().map(|node| node.kind).enumerate() {
            for edge in graph.forward_range(node) {
                if graph.forward_precisions[edge] != DependencyEdgePrecision::Confirmed {
                    continue;
                }
                let target = graph.forward_targets[edge] as usize;
                match (kind, graph.nodes[target].kind) {
                    (DependencyNodeKind::File, DependencyNodeKind::File) => {
                        if let (Some(source), Some(target)) = (path_of[node], path_of[target]) {
                            direct[source].push(target);
                        }
                    }
                    (DependencyNodeKind::File, DependencyNodeKind::Package) => {
                        if let Some(source) = path_of[node] {
                            packages[source].push(target);
                        }
                    }
                    (DependencyNodeKind::Package, DependencyNodeKind::File)
                        if matches!(
                            graph.forward_kinds[edge],
                            DependencyEdgeKind::PackageMember | DependencyEdgeKind::PackageRoot
                        ) =>
                    {
                        if let Some(member) = path_of[target] {
                            memberships[member][index].push(node);
                        }
                    }
                    _ => {}
                }
            }
        }
        for list in direct.iter_mut().chain(packages.iter_mut()) {
            list.sort_unstable();
            list.dedup();
        }
        for membership in memberships.iter_mut() {
            membership[index].sort_unstable();
            membership[index].dedup();
        }
        Self {
            direct,
            packages,
            package_groups: HashMap::new(),
        }
    }
}

impl SourceTargets {
    fn new(groups: usize) -> Self {
        Self {
            epoch: 0,
            stamps: vec![0; groups],
            presences: vec![0; groups],
            groups: Vec::new(),
            explicit: Vec::new(),
        }
    }

    fn package_presence(&self, group: Option<usize>) -> Option<Presence> {
        group
            .filter(|group| self.stamps[*group] == self.epoch)
            .map(|group| self.presences[group])
            .filter(|presence| *presence != 0)
    }
}
