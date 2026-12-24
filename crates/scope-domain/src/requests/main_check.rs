use super::{RequestChange, RequestStackStatus};

const NAMED_CONFLICTS_MAX: usize = 100;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RequestMainCheck {
    #[default]
    NotNeeded,
    Clean,
    Conflicts(RequestMainConflicts),
    Outdated,
    Unfinished,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestMainConflicts {
    pub paths: Vec<String>,
    pub total: usize,
}

impl RequestMainCheck {
    pub fn of_conflicts(mut paths: Vec<String>) -> Self {
        if paths.is_empty() {
            return Self::Clean;
        }
        paths.sort();
        let total = paths.len();
        paths.truncate(NAMED_CONFLICTS_MAX);
        Self::Conflicts(RequestMainConflicts { paths, total })
    }

    pub fn conflicts(&self) -> Option<&RequestMainConflicts> {
        match self {
            Self::Conflicts(conflicts) => Some(conflicts),
            Self::NotNeeded | Self::Clean | Self::Outdated | Self::Unfinished => None,
        }
    }

    pub(super) fn stack_status(&self) -> Option<RequestStackStatus> {
        match self {
            Self::Conflicts(_) => Some(RequestStackStatus::IntegrationConflict),
            Self::Outdated => Some(RequestStackStatus::NeedsMainUpdate),
            Self::NotNeeded | Self::Clean | Self::Unfinished => None,
        }
    }
}

impl RequestChange {
    pub fn apply_main_check(&mut self, check: &RequestMainCheck) {
        if let Some(status) = check.stack_status() {
            self.stack_status = status;
        }
    }
}
