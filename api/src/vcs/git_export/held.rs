use super::{Anchor, ExportedRepo, RequestTip, anchored::known_tips, fast_import};
use crate::{error::ApiError, state::AppState, vcs::access::NativeRepo};
use std::collections::{BTreeMap, BTreeSet};

pub(in crate::vcs) struct Held {
    commits: Vec<Anchor>,
    pub(in crate::vcs) haves: Vec<String>,
}

impl Held {
    pub(in crate::vcs) fn nothing(haves: Vec<String>) -> Self {
        Self {
            commits: Vec::new(),
            haves,
        }
    }

    pub(super) fn among(listed: &BTreeMap<String, Anchor>, haves: &[String]) -> Self {
        let by_oid = listed
            .values()
            .map(|commit| (commit.oid.as_str(), commit))
            .collect::<BTreeMap<_, _>>();
        let mut commits = BTreeMap::new();
        let mut on_main = BTreeSet::new();
        for have in haves {
            let mut offered = by_oid.get(have.as_str());
            while let Some(commit) = offered {
                if commits.insert(&commit.oid, *commit).is_some() {
                    break;
                }
                let parent = commit.first_parent().unwrap_or_default();
                offered = by_oid.get(parent);
                if offered.is_none() {
                    on_main.insert(parent.to_string());
                }
            }
        }
        Self {
            commits: commits.into_values().cloned().collect(),
            haves: haves.iter().cloned().chain(on_main).collect(),
        }
    }

    pub(in crate::vcs) async fn add_to(
        self,
        exported: ExportedRepo,
    ) -> Result<ExportedRepo, ApiError> {
        if self.commits.is_empty() {
            return Ok(exported);
        }
        crate::git::run_blocking(move || {
            fast_import::write_commits(&exported.repo, self.connected_to(&exported))?;
            Ok(exported)
        })
        .await
    }

    fn connected_to(&self, exported: &ExportedRepo) -> Vec<&Anchor> {
        let by_oid = self
            .commits
            .iter()
            .map(|commit| (commit.oid.as_str(), commit))
            .collect::<BTreeMap<_, _>>();
        let connected = |commit: &&Anchor| {
            std::iter::successors(Some(*commit), |commit| {
                by_oid.get(commit.first_parent()?).copied()
            })
            .last()
            .and_then(Anchor::first_parent)
            .is_some_and(|parent| exported.commit_seqs.contains_key(parent))
        };
        self.commits.iter().filter(connected).collect()
    }
}

pub(in crate::vcs) async fn holds_request(
    state: &AppState,
    repo: &NativeRepo,
    tips: &[RequestTip],
    held: &[String],
) -> Result<bool, ApiError> {
    if tips.is_empty() {
        return Ok(false);
    }
    let known = known_tips(state, repo, tips, &[]).await?;
    Ok(known
        .commits
        .values()
        .any(|commit| held.contains(&commit.oid)))
}
