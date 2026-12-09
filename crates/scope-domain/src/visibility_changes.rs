use super::{content::SourceBlob, policy::ScopePath};
use crate::views::{ViewsTransition, ZoneId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisibilityChangeSet {
    pub occurred_at_unix: Option<i64>,
    pub id: String,
    pub anchor_commit_id: Option<String>,
    pub source_update_id: Option<String>,
    pub author_id: String,
    pub changes: Vec<VisibilityChange>,
    pub views: Option<ViewsTransition>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisibilityChange {
    pub path: ScopePath,
    pub old_label: ZoneId,
    pub new_label: ZoneId,
    pub current_content: Option<SourceBlob>,
}

impl VisibilityChangeSet {
    pub fn new(
        id: String,
        anchor_commit_id: Option<String>,
        source_update_id: Option<String>,
        author_id: String,
        changes: Vec<VisibilityChange>,
        views: Option<ViewsTransition>,
    ) -> Result<Self, &'static str> {
        if id.is_empty() || author_id.is_empty() {
            return Err("visibility change set id and author must not be empty");
        }
        if changes.is_empty() && views.is_none() {
            return Err("visibility change set must change a label or the views");
        }
        if views
            .as_ref()
            .is_some_and(|transition| transition.before == transition.after)
        {
            return Err("visibility change set cannot contain a no-op views transition");
        }
        if changes
            .iter()
            .any(|change| change.old_label == change.new_label)
        {
            return Err("visibility change set cannot contain no-op changes");
        }
        let unique_paths = changes
            .iter()
            .map(|change| &change.path)
            .collect::<BTreeSet<_>>();
        if unique_paths.len() != changes.len() {
            return Err("visibility change set cannot contain duplicate paths");
        }

        Ok(Self {
            occurred_at_unix: None,
            id,
            anchor_commit_id,
            source_update_id,
            author_id,
            changes,
            views,
        })
    }
}

pub fn visibility_change_set_id(next_change_version: u64) -> String {
    format!("vchg_{next_change_version}")
}
