use super::VisibleChange;
use crate::vcs::{access::NativeRepo, read::credit_parts, rebuild::REBUILD_AUTHOR};
use scope_domain::{github::main_sync::github_change_author_label, history::HistoryEntryKind};
use scope_postgres::db::NativeChangeSummary;
use std::collections::BTreeMap;

pub(super) struct VisibleSummary {
    pub(super) change: NativeChangeSummary,
    pub(super) time: Option<i64>,
}

impl VisibleSummary {
    pub(super) fn of(repo: &NativeRepo, mut change: NativeChangeSummary) -> Option<Self> {
        let hidden = change
            .control_paths
            .iter()
            .filter(|(zone, path)| !repo.shows(zone, path))
            .count() as u64;
        change.file_count = change.file_count.saturating_sub(hidden);
        let parts = (
            change.author_id.as_str(),
            change.message.as_str(),
            change.occurred_at_unix,
        );
        let credit = credit_parts(repo, parts, change.other_zones || hidden > 0);
        (change.author_id, change.message) = (credit.author, credit.message);
        let time = credit.time;
        (change.file_count > 0).then_some(Self { change, time })
    }

    pub(super) fn kind(&self) -> HistoryEntryKind {
        if self.change.author_id == REBUILD_AUTHOR {
            HistoryEntryKind::VisibilityChange
        } else {
            HistoryEntryKind::Push
        }
    }

    pub(super) fn id(&self) -> String {
        self.change.change_id.to_hex()
    }

    pub(super) fn author(&self) -> Option<&str> {
        let author = self.change.author_id.as_str();
        (!matches!(author, "" | REBUILD_AUTHOR)).then_some(author)
    }

    pub(super) fn author_label(&self, handles: &BTreeMap<String, String>) -> Option<String> {
        let author = self.author()?;
        github_change_author_label(author).or_else(|| handles.get(author).cloned())
    }

    pub(super) fn matches(&self, search: Option<&str>) -> bool {
        search.is_none_or(|search| {
            let message = self.change.message.to_lowercase();
            message.contains(&search.to_lowercase())
        })
    }
}

impl From<VisibleChange> for VisibleSummary {
    fn from(visible: VisibleChange) -> Self {
        let file_count = visible
            .change
            .zones
            .iter()
            .map(|zone| zone.ops.len() as u64);
        Self {
            time: visible.time,
            change: NativeChangeSummary {
                change_id: visible.change.change_id,
                repo_seq: visible.change.repo_seq,
                file_count: file_count.sum(),
                control_paths: Vec::new(),
                other_zones: visible.change.other_zones,
                occurred_at_unix: visible.change.occurred_at_unix,
                author_id: visible.change.author_id,
                message: visible.change.message,
            },
        }
    }
}
