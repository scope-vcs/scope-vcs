use crate::{
    github::review_bots::GitHubReviewBot,
    requests::GitHubReviewRequest,
    views::{ViewId, Views},
};
use serde::{Deserialize, Serialize};

mod codex_state;
pub use codex_state::is_codex_review_comment;
use codex_state::{CODEX_REVIEW_BOT_LOGIN, CodexReviewState, receipt_reports_latest_run};

#[cfg(test)]
mod tests;

pub const REVIEW_BOT_START_DEADLINE_SECS: u64 = 30 * 60;
pub const ENDED_PULL_REQUEST_BOT_WATCH_SECS: u64 = 30 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitHubReviewBotState {
    NotStarted,
    Working,
    Commented,
    Clear,
    TimedOut,
}

impl GitHubReviewBotState {
    pub const UNFINISHED: [Self; 2] = [Self::NotStarted, Self::Working];

    pub fn is_done(self) -> bool {
        matches!(self, Self::Commented | Self::Clear)
    }

    pub fn holds_merge(self) -> bool {
        Self::UNFINISHED.contains(&self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitHubBotReaction {
    Eyes,
    ThumbsUp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitHubReviewBotSignal {
    Reviewed {
        login: String,
        review_id: u64,
        commit_oid: String,
    },
    Reacted {
        login: String,
        reaction: GitHubBotReaction,
        at_unix: u64,
    },
    Commented {
        login: String,
        body: String,
        written_at_unix: u64,
    },
}

impl GitHubReviewBotSignal {
    fn login(&self) -> &str {
        match self {
            Self::Reviewed { login, .. }
            | Self::Reacted { login, .. }
            | Self::Commented { login, .. } => login,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportedReviews<'a> {
    pub review_ids: &'a [u64],
    pub open_finding_authors: &'a [String],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubReviewBotStatus {
    pub login: String,
    pub head_oid: String,
    pub state: GitHubReviewBotState,
}

pub fn github_review_bot_statuses(
    bots: &[GitHubReviewBot],
    signals: &[GitHubReviewBotSignal],
    head_oid: &str,
    head_delivered_at_unix: Option<u64>,
    imported: ImportedReviews<'_>,
    review_request: Option<&GitHubReviewRequest>,
    now_unix: u64,
) -> Vec<GitHubReviewBotStatus> {
    let start_deadline_passed = review_request.is_some_and(|request| {
        request.head_oid == head_oid
            && now_unix
                >= request
                    .at_unix
                    .saturating_add(REVIEW_BOT_START_DEADLINE_SECS)
    });
    bots.iter()
        .map(|bot| {
            let signals = signals
                .iter()
                .filter(|signal| bot.login.names(signal.login()))
                .collect::<Vec<_>>();
            let state = bot_state(
                bot.login.names(CODEX_REVIEW_BOT_LOGIN),
                &signals,
                head_oid,
                head_delivered_at_unix,
                imported.review_ids,
                imported
                    .open_finding_authors
                    .iter()
                    .any(|author| bot.login.names(author)),
            );
            GitHubReviewBotStatus {
                login: bot.login.as_str().to_string(),
                head_oid: head_oid.to_string(),
                state: if state == GitHubReviewBotState::NotStarted
                    && start_deadline_passed
                    && !signalled_head(&signals, head_oid)
                {
                    GitHubReviewBotState::TimedOut
                } else {
                    state
                },
            }
        })
        .collect()
}

pub fn github_reviews_awaiting_import(
    bots: &[GitHubReviewBot],
    signals: &[GitHubReviewBotSignal],
    head_oid: &str,
    imported_review_ids: &[u64],
) -> Vec<u64> {
    signals
        .iter()
        .filter_map(|signal| match signal {
            GitHubReviewBotSignal::Reviewed {
                login,
                review_id,
                commit_oid,
            } if commit_oid == head_oid
                && !imported_review_ids.contains(review_id)
                && bots.iter().any(|bot| bot.login.names(login)) =>
            {
                Some(*review_id)
            }
            GitHubReviewBotSignal::Reviewed { .. }
            | GitHubReviewBotSignal::Reacted { .. }
            | GitHubReviewBotSignal::Commented { .. } => None,
        })
        .collect()
}

fn signalled_head(signals: &[&GitHubReviewBotSignal], head_oid: &str) -> bool {
    signals.iter().any(|signal| match signal {
        GitHubReviewBotSignal::Reviewed { commit_oid, .. } => commit_oid == head_oid,
        GitHubReviewBotSignal::Commented { body, .. } => {
            CodexReviewState::parse(body).is_some_and(|state| state.state_for(head_oid).is_some())
        }
        GitHubReviewBotSignal::Reacted { .. } => false,
    })
}

fn bot_state(
    reports_state: bool,
    signals: &[&GitHubReviewBotSignal],
    head_oid: &str,
    head_delivered_at_unix: Option<u64>,
    imported_review_ids: &[u64],
    holds_open_findings: bool,
) -> GitHubReviewBotState {
    let reacted = |wanted: GitHubBotReaction| {
        signals.iter().any(|signal| {
            matches!(signal, GitHubReviewBotSignal::Reacted { reaction, at_unix, .. }
            if *reaction == wanted
                && head_delivered_at_unix.is_some_and(|delivered| match wanted {
                    GitHubBotReaction::Eyes => *at_unix >= delivered,
                    GitHubBotReaction::ThumbsUp => *at_unix > delivered,
                }))
        })
    };
    let working = || {
        if reacted(GitHubBotReaction::Eyes) {
            GitHubReviewBotState::Working
        } else {
            GitHubReviewBotState::NotStarted
        }
    };
    let reported = signals
        .iter()
        .filter_map(|signal| match signal {
            GitHubReviewBotSignal::Commented {
                body,
                written_at_unix,
                ..
            } => CodexReviewState::parse(body).map(|state| (*written_at_unix, state)),
            GitHubReviewBotSignal::Reviewed { .. } | GitHubReviewBotSignal::Reacted { .. } => None,
        })
        .collect::<Vec<_>>();
    let receipted_without_review = reported
        .iter()
        .map(|(reported_at_unix, _)| *reported_at_unix)
        .max()
        .is_some_and(|reported_at_unix| {
            signals.iter().any(|signal| {
                matches!(signal, GitHubReviewBotSignal::Commented { body, written_at_unix, .. }
                    if receipt_reports_latest_run(body, *written_at_unix, head_oid, reported_at_unix))
            })
        });
    let head_reviews = signals
        .iter()
        .filter_map(|signal| match signal {
            GitHubReviewBotSignal::Reviewed {
                review_id,
                commit_oid,
                ..
            } if commit_oid == head_oid => Some(*review_id),
            GitHubReviewBotSignal::Reviewed { .. }
            | GitHubReviewBotSignal::Reacted { .. }
            | GitHubReviewBotSignal::Commented { .. } => None,
        })
        .collect::<Vec<_>>();
    let unimported_review = head_reviews
        .iter()
        .any(|review_id| !imported_review_ids.contains(review_id));
    if reports_state || !reported.is_empty() {
        let states = reported
            .iter()
            .filter_map(|(_, state)| state.state_for(head_oid))
            .collect::<Vec<_>>();
        let state = states
            .iter()
            .copied()
            .find(|state| state.is_done())
            .or_else(|| states.first().copied())
            .unwrap_or_else(working);
        let findings_unseen = reported
            .iter()
            .any(|(_, state)| state.reports_unresolved_findings_for(head_oid))
            && head_reviews.is_empty()
            && !receipted_without_review
            && !holds_open_findings;
        return if state.is_done() && (unimported_review || findings_unseen) {
            GitHubReviewBotState::Working
        } else {
            state
        };
    }
    if unimported_review {
        GitHubReviewBotState::Working
    } else if !head_reviews.is_empty() {
        GitHubReviewBotState::Commented
    } else if reacted(GitHubBotReaction::ThumbsUp) {
        GitHubReviewBotState::Clear
    } else {
        working()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestReviewsOutcome {
    Clear,
    Pending,
    FindingsOpen,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RequestBotReviews {
    pub bots: Vec<GitHubReviewBot>,
    pub statuses: Vec<GitHubReviewBotStatus>,
    pub open_finding_authors: Vec<String>,
    pub pull_requests_open: bool,
}

impl RequestBotReviews {
    pub fn enforced(&self) -> bool {
        self.pull_requests_open && self.bots.iter().any(|bot| bot.required)
    }

    pub fn state_of(&self, bot: &GitHubReviewBot, head_oid: &str) -> GitHubReviewBotState {
        self.statuses
            .iter()
            .find(|status| status.head_oid == head_oid && bot.login.names(&status.login))
            .map_or(GitHubReviewBotState::NotStarted, |status| status.state)
    }

    fn has_open_findings(&self) -> bool {
        self.open_finding_authors
            .iter()
            .any(|author| self.bots.iter().any(|bot| bot.login.names(author)))
    }
}

pub fn request_reviews_outcome(
    view: &ViewId,
    head_oid: &str,
    views: &Views,
    reviews: &RequestBotReviews,
) -> RequestReviewsOutcome {
    let mut required = reviews.bots.iter().filter(|bot| bot.required);
    if view != views.full() || !reviews.enforced() {
        RequestReviewsOutcome::Clear
    } else if reviews.has_open_findings() {
        RequestReviewsOutcome::FindingsOpen
    } else if required.any(|bot| reviews.state_of(bot, head_oid).holds_merge()) {
        RequestReviewsOutcome::Pending
    } else {
        RequestReviewsOutcome::Clear
    }
}
