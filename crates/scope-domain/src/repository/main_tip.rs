use super::{RepoLifecycleState, RepoRecord, RepositoryIncarnation, git::GitHead};
use crate::{
    content::SourceBlob,
    policy::{LabelRule, Policy, ScopePath},
    projection::{
        LabelledTree, LogicalCommit, Projection, ProjectionCursor, SourceGraph, project_graph_after,
    },
    repo_config::RepoConfig,
    repository::updates::RequestMergeOrigin,
    reviewed_updates::{
        content::{ContentPushState, ReviewedUpdateInput, accept_request_merge},
        error::{ReviewedUpdateError, ReviewedUpdateResult},
    },
    views::ViewId,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MainVersion {
    pub content_version: u64,
    pub head_oid: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("repository main moved outside the merges prepared on it")]
pub struct MainMoved;

#[derive(Clone, Debug)]
pub struct MainTip {
    pub record: RepoRecord,
    pub repo_config: RepoConfig,
    pub git_head: Option<GitHead>,
    policy: Policy,
    known: BTreeMap<ScopePath, Option<SourceBlob>>,
    opened: MainVersion,
    appended: Vec<AppendedCommit>,
}

#[derive(Clone, Debug)]
struct AppendedCommit {
    commit: LogicalCommit,
    version: MainVersion,
}

pub struct ProjectedDelta {
    pub projection: Projection,
    pub cursor: ProjectionCursor,
    pub paths: BTreeSet<ScopePath>,
}

impl MainTip {
    pub fn open(
        record: RepoRecord,
        repo_config: RepoConfig,
        policy: Policy,
        git_head: Option<GitHead>,
    ) -> Self {
        let opened = MainVersion {
            content_version: record.content_version,
            head_oid: git_head.as_ref().map(|head| head.head_oid.clone()),
        };
        Self {
            record,
            repo_config,
            git_head,
            policy,
            known: BTreeMap::new(),
            opened,
            appended: Vec::new(),
        }
    }

    pub fn incarnation(&self) -> RepositoryIncarnation {
        self.record.incarnation()
    }

    pub fn version(&self) -> MainVersion {
        self.appended
            .last()
            .map_or_else(|| self.opened.clone(), |last| last.version.clone())
    }

    pub fn position(&self, version: &MainVersion) -> Option<usize> {
        if *version == self.opened {
            return Some(0);
        }
        self.appended
            .iter()
            .position(|appended| appended.version == *version)
            .map(|index| index + 1)
    }

    pub fn lies_between(
        &self,
        version: &MainVersion,
        from: &MainVersion,
        to: &MainVersion,
    ) -> bool {
        match (
            self.position(from),
            self.position(version),
            self.position(to),
        ) {
            (Some(from), Some(version), Some(to)) => from <= version && version <= to,
            _ => false,
        }
    }

    pub fn known_paths(&self) -> usize {
        self.known.len()
    }

    pub fn unknown_paths<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a ScopePath>,
    ) -> Vec<ScopePath> {
        paths
            .into_iter()
            .filter(|path| !self.known.contains_key(*path))
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    pub fn learn(
        &mut self,
        persisted: &MainVersion,
        paths: &[ScopePath],
        mut files: BTreeMap<ScopePath, SourceBlob>,
        rules: Vec<LabelRule>,
    ) -> Result<(), MainMoved> {
        self.position(persisted).ok_or(MainMoved)?;
        let learned = paths
            .iter()
            .filter(|path| !self.known.contains_key(*path))
            .cloned()
            .collect::<BTreeSet<_>>();
        for path in &learned {
            self.known.insert(path.clone(), files.remove(path));
        }
        self.policy = self.policy.clone().join_rules(
            rules
                .into_iter()
                .filter(|rule| learned.contains(&rule.path)),
        );
        Ok(())
    }

    pub fn accept_request_merge(
        &mut self,
        update: ReviewedUpdateInput,
        origin: RequestMergeOrigin,
    ) -> ReviewedUpdateResult<()> {
        let mut live_files = BTreeMap::new();
        for change in &update.changes {
            match self.known.get(&change.path) {
                Some(Some(content)) => {
                    live_files.insert(change.path.clone(), content.clone());
                }
                Some(None) => {}
                None => {
                    return Err(ReviewedUpdateError::Conflict(
                        "merge changed a path its main state did not load",
                    ));
                }
            }
        }
        let accepted = accept_request_merge(
            ContentPushState {
                change_version: self.record.change_version,
                content_version: self.record.content_version,
                policy: self.policy.clone(),
                repo_config: self.repo_config.clone(),
                live_files,
                git_head: self.git_head.clone(),
            },
            update,
            origin,
        )?;
        for change in &accepted.logical_commit.changes {
            self.known
                .insert(change.path.clone(), change.new_content.clone());
        }
        self.record.change_version = accepted.change_version;
        self.record.content_version = accepted.content_version;
        self.record.lifecycle_state = RepoLifecycleState::Ready;
        self.policy = accepted.policy;
        self.git_head = Some(accepted.git_head);
        self.appended.push(AppendedCommit {
            commit: accepted.logical_commit,
            version: MainVersion {
                content_version: self.record.content_version,
                head_oid: self.git_head.as_ref().map(|head| head.head_oid.clone()),
            },
        });
        Ok(())
    }

    pub fn changed_paths_after(&self, folded: usize) -> BTreeSet<ScopePath> {
        self.commits_after(folded)
            .flat_map(|commit| commit.changes.iter().map(|change| change.path.clone()))
            .collect()
    }

    pub fn project_after(
        &self,
        cursor: &ProjectionCursor,
        folded: usize,
        view: &ViewId,
    ) -> ProjectedDelta {
        let graph = SourceGraph {
            repo_id: self.record.id.clone(),
            commits: self.commits_after(folded).cloned().collect(),
        };
        let projection = project_graph_after(cursor, &LabelledTree::default(), &graph, &[], view);
        ProjectedDelta {
            cursor: cursor.advanced(&projection, &graph, &[]),
            paths: projection
                .commits
                .iter()
                .flat_map(|commit| commit.changes.iter().map(|change| change.path.clone()))
                .collect(),
            projection,
        }
    }

    pub fn graph_after(
        &self,
        mut persisted_graph: SourceGraph,
        persisted: &MainVersion,
    ) -> Result<SourceGraph, MainMoved> {
        let landed = self.position(persisted).ok_or(MainMoved)?;
        if landed > 0
            && persisted_graph.commits.last().map(|commit| &commit.id)
                != Some(&self.appended[landed - 1].commit.id)
        {
            return Err(MainMoved);
        }
        persisted_graph
            .commits
            .extend(self.commits_after(landed).cloned());
        Ok(persisted_graph)
    }

    fn commits_after(&self, folded: usize) -> impl Iterator<Item = &LogicalCommit> {
        self.appended
            .get(folded..)
            .unwrap_or_default()
            .iter()
            .map(|appended| &appended.commit)
    }
}

#[cfg(test)]
mod tests;
