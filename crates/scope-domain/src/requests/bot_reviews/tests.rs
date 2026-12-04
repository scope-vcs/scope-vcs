use super::*;
use crate::github::review_bots::GitHubBotLogin;
use crate::requests::fixtures::{agent, views_with_agent};

const HEAD: &str = "1196d9ca5d1e0e7b8b1f6f0d6c2d3a4b5c6d7e8f";
const OLD: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f901234567";
const CODEX: &str = "chatgpt-codex-connector[bot]";
const GREPTILE: &str = "greptile-apps[bot]";
const PUSHED_AT: u64 = 1_000;

fn bot(login: &str, required: bool) -> GitHubReviewBot {
    GitHubReviewBot {
        login: GitHubBotLogin::parse(login).unwrap(),
        required,
    }
}

fn codex_comment(code_review: &str, security_review: &str) -> String {
    format!(
        "<!-- codex-pull-request-review-summary -->\n\
         <!-- codex-review-state:v1 {{\"code_review\":{code_review},\"security_review\":{security_review}}} -->\n\
         <!-- codex-security-review:v1 {{\"blockingSeverityThreshold\":\"P0\",\"headSha\":\"{HEAD}\",\"mergeGateEnabled\":false,\"pullRequestNumber\":727,\"repository\":\"scope-vcs/scope-vcs\",\"status\":\"running\"}} -->\n\
         ## Codex Review Summary ..."
    )
}

fn part(commit_sha: &str, status: &str, findings: &str) -> String {
    format!(
        "{{\"commit_sha\":\"{commit_sha}\",\"has_any_findings\":{findings},\"has_unresolved_findings\":{findings},\"status\":\"{status}\"}}"
    )
}

const IMPORTED_REVIEW: u64 = 7;

fn state(signals: &[GitHubReviewBotSignal], login: &str) -> GitHubReviewBotState {
    state_after_imports(signals, login, &[IMPORTED_REVIEW])
}

fn state_after_imports(
    signals: &[GitHubReviewBotSignal],
    login: &str,
    imported_review_ids: &[u64],
) -> GitHubReviewBotState {
    state_holding(signals, login, imported_review_ids, &[])
}

fn state_holding(
    signals: &[GitHubReviewBotSignal],
    login: &str,
    imported_review_ids: &[u64],
    open_finding_authors: &[String],
) -> GitHubReviewBotState {
    github_review_bot_statuses(
        &[bot(login, true)],
        signals,
        HEAD,
        Some(PUSHED_AT),
        ImportedReviews {
            review_ids: imported_review_ids,
            open_finding_authors,
        },
        None,
        PUSHED_AT,
    )[0]
    .state
}

fn reviewed(login: &str, review_id: u64, commit_oid: &str) -> GitHubReviewBotSignal {
    GitHubReviewBotSignal::Reviewed {
        login: login.to_string(),
        review_id,
        commit_oid: commit_oid.to_string(),
    }
}

fn reacted(login: &str, reaction: GitHubBotReaction, at_unix: u64) -> GitHubReviewBotSignal {
    GitHubReviewBotSignal::Reacted {
        login: login.to_string(),
        reaction,
        at_unix,
    }
}

fn codex_receipt(reviewed_commit: &str) -> String {
    format!(
        "<!-- codex-review-receipt:v1 -->\n\n\
         Codex Review: Didn't find any major issues. :tada:\n\n\
         **Reviewed commit:** `{reviewed_commit}`\n\n\
         <details> <summary>About Codex in GitHub</summary></details>"
    )
}

fn commented(body: String) -> GitHubReviewBotSignal {
    commented_at(body, PUSHED_AT)
}

fn commented_at(body: String, written_at_unix: u64) -> GitHubReviewBotSignal {
    GitHubReviewBotSignal::Commented {
        login: CODEX.to_string(),
        body,
        written_at_unix,
    }
}

#[test]
fn codex_state_comment_is_done_when_the_code_review_and_every_review_naming_the_head_completed() {
    let running = codex_comment(
        &part(HEAD, "running", "null"),
        &part(HEAD, "running", "null"),
    );
    assert_eq!(
        CodexReviewState::parse(&running).unwrap().state_for(HEAD),
        Some(GitHubReviewBotState::Working)
    );
    let half = codex_comment(
        &part(HEAD, "completed", "false"),
        &part(HEAD, "running", "null"),
    );
    assert_eq!(
        CodexReviewState::parse(&half).unwrap().state_for(HEAD),
        Some(GitHubReviewBotState::Working)
    );
    let clear = codex_comment(
        &part(HEAD, "completed", "false"),
        &part(HEAD, "completed", "false"),
    );
    assert_eq!(
        CodexReviewState::parse(&clear).unwrap().state_for(HEAD),
        Some(GitHubReviewBotState::Clear)
    );
    let found = codex_comment(
        &part(HEAD, "completed", "false"),
        &part(HEAD, "completed", "true"),
    );
    assert_eq!(
        CodexReviewState::parse(&found).unwrap().state_for(HEAD),
        Some(GitHubReviewBotState::Commented)
    );
    let older = codex_comment(
        &part(OLD, "completed", "false"),
        &part(OLD, "completed", "false"),
    );
    assert_eq!(
        CodexReviewState::parse(&older).unwrap().state_for(HEAD),
        None
    );
    for (code_review, security_review, expected) in [
        (
            part(HEAD, "completed", "false"),
            part(OLD, "completed", "true"),
            GitHubReviewBotState::Clear,
        ),
        (
            part(HEAD, "completed", "true"),
            part(OLD, "running", "null"),
            GitHubReviewBotState::Commented,
        ),
        (
            part(OLD, "completed", "false"),
            part(HEAD, "completed", "false"),
            GitHubReviewBotState::Working,
        ),
    ] {
        let comment = codex_comment(&code_review, &security_review);
        assert_eq!(
            CodexReviewState::parse(&comment).unwrap().state_for(HEAD),
            Some(expected),
            "{comment}"
        );
    }
    let not_run = "{\"commit_sha\":null,\"has_any_findings\":null,\"has_unresolved_findings\":null,\"status\":null}";
    let requested_code_review = codex_comment(&part(HEAD, "completed", "false"), not_run);
    assert_eq!(
        state(&[commented(requested_code_review)], CODEX),
        GitHubReviewBotState::Clear
    );
    let nothing_ran = codex_comment(not_run, not_run);
    assert_eq!(CodexReviewState::parse(&nothing_ran), None);
    let code_only = "<!-- codex-review-state:v1 {\"code_review\":".to_string()
        + &part(HEAD, "completed", "false")
        + "} -->";
    assert_eq!(
        CodexReviewState::parse(&code_only).unwrap().state_for(HEAD),
        Some(GitHubReviewBotState::Clear)
    );
}

#[test]
fn malformed_codex_state_comments_report_nothing() {
    assert!(is_codex_review_comment(&codex_comment("{}", "{}")));
    assert!(is_codex_review_comment(&codex_receipt("1196d9ca5d")));
    assert!(!is_codex_review_comment(
        "<!-- codex-pull-request-review-summary -->"
    ));
    for body in [
        String::new(),
        "## Codex Review Summary".to_string(),
        "<!-- codex-review-state:v1 {\"code_review\":".to_string(),
        "<!-- codex-review-state:v1 not json -->".to_string(),
        "<!-- codex-review-state:v1 [] -->".to_string(),
        "<!-- codex-review-state:v1 {} -->".to_string(),
        "<!-- codex-review-state:v1 {\"code_review\":{\"status\":\"completed\"}} -->".to_string(),
        "<!-- codex-review-state:v1 {\"code_review\":\"done\"} -->".to_string(),
        "<!-- codex-review-state:v2 {\"code_review\":".to_string()
            + &part(HEAD, "completed", "false")
            + "} -->",
    ] {
        assert_eq!(CodexReviewState::parse(&body), None, "{body}");
    }
    let short = codex_comment(
        &part("1196d9", "completed", "false"),
        &part("not-a-sha", "completed", "false"),
    );
    assert_eq!(
        CodexReviewState::parse(&short).unwrap().state_for(HEAD),
        None
    );
}

#[test]
fn one_malformed_review_object_invalidates_the_whole_state_comment() {
    let completed = part(HEAD, "completed", "false");
    for security_review in [
        format!(
            "{{\"commit_sha\":\"{HEAD}\",\"has_any_findings\":false,\"has_unresolved_findings\":false,\"status\":false}}"
        ),
        format!(
            "{{\"commit_sha\":\"{HEAD}\",\"has_any_findings\":false,\"has_unresolved_findings\":false}}"
        ),
        "{\"commit_sha\":7,\"has_any_findings\":false,\"has_unresolved_findings\":false,\"status\":\"completed\"}".to_string(),
        "{\"commit_sha\":null,\"has_any_findings\":false,\"has_unresolved_findings\":false,\"status\":\"completed\"}".to_string(),
        "{\"commit_sha\":null}".to_string(),
        "null".to_string(),
        "\"completed\"".to_string(),
    ] {
        let comment = codex_comment(&completed, &security_review);
        assert_eq!(CodexReviewState::parse(&comment), None, "{security_review}");
        assert_eq!(
            state(&[commented(comment)], CODEX),
            GitHubReviewBotState::NotStarted,
            "{security_review}"
        );
    }
    let with_other_fields =
        format!("<!-- codex-review-state:v1 {{\"version\":2,\"code_review\":{completed}}} -->");
    assert_eq!(
        CodexReviewState::parse(&with_other_fields)
            .unwrap()
            .state_for(HEAD),
        Some(GitHubReviewBotState::Clear)
    );
}

#[test]
fn a_state_comment_names_the_head_only_by_its_full_sha() {
    let same_prefix = "1196d9ca00000000000000000000000000000000";
    for named in [
        "1196d9ca",
        "1196d9ca5d1e0e7b8b1f6f0d6c2d3a4b5c6d7e8",
        same_prefix,
        &HEAD.to_ascii_uppercase(),
    ] {
        let comment = codex_comment(
            &part(named, "completed", "false"),
            &part(named, "completed", "false"),
        );
        assert_eq!(
            CodexReviewState::parse(&comment).unwrap().state_for(HEAD),
            None,
            "{named}"
        );
    }
    let exact = codex_comment(
        &part(HEAD, "completed", "false"),
        &part(HEAD, "completed", "false"),
    );
    assert_eq!(
        CodexReviewState::parse(&exact).unwrap().state_for(HEAD),
        Some(GitHubReviewBotState::Clear)
    );
}

#[test]
fn a_bot_is_done_after_reviewing_the_head_or_approving_after_it_was_pushed() {
    let reviewed = |commit_oid: &str| reviewed("Greptile-Apps[bot]", IMPORTED_REVIEW, commit_oid);
    assert_eq!(state(&[], GREPTILE), GitHubReviewBotState::NotStarted);
    assert_eq!(
        state(&[reacted(GREPTILE, GitHubBotReaction::Eyes, 1)], GREPTILE),
        GitHubReviewBotState::NotStarted
    );
    assert_eq!(
        state(
            &[reacted(GREPTILE, GitHubBotReaction::Eyes, PUSHED_AT + 1)],
            GREPTILE
        ),
        GitHubReviewBotState::Working
    );
    assert_eq!(
        state(&[reviewed(OLD)], GREPTILE),
        GitHubReviewBotState::NotStarted
    );
    assert_eq!(
        state(
            &[
                reviewed(HEAD),
                reacted(GREPTILE, GitHubBotReaction::Eyes, 1)
            ],
            GREPTILE
        ),
        GitHubReviewBotState::Commented
    );
    assert_eq!(
        state(
            &[reacted(
                GREPTILE,
                GitHubBotReaction::ThumbsUp,
                PUSHED_AT + 1
            )],
            GREPTILE
        ),
        GitHubReviewBotState::Clear
    );
    for same_second_or_earlier in [PUSHED_AT, PUSHED_AT - 1] {
        assert_eq!(
            state(
                &[reacted(
                    GREPTILE,
                    GitHubBotReaction::ThumbsUp,
                    same_second_or_earlier
                )],
                GREPTILE
            ),
            GitHubReviewBotState::NotStarted
        );
    }
    assert_eq!(
        github_review_bot_statuses(
            &[bot(GREPTILE, true)],
            &[reacted(GREPTILE, GitHubBotReaction::ThumbsUp, PUSHED_AT)],
            HEAD,
            None,
            ImportedReviews::default(),
            None,
            PUSHED_AT,
        )[0]
        .state,
        GitHubReviewBotState::NotStarted
    );
    assert_eq!(
        state(
            &[
                reacted("octo-reviewer[bot]", GitHubBotReaction::ThumbsUp, PUSHED_AT),
                reacted(GREPTILE, GitHubBotReaction::Eyes, PUSHED_AT + 1),
            ],
            GREPTILE
        ),
        GitHubReviewBotState::Working
    );
}

#[test]
fn a_bot_with_a_state_comment_is_done_only_when_the_comment_says_so() {
    let thumbs_up = reacted(CODEX, GitHubBotReaction::ThumbsUp, PUSHED_AT + 1);
    let eyes = reacted(CODEX, GitHubBotReaction::Eyes, PUSHED_AT + 1);
    let older = commented(codex_comment(
        &part(OLD, "completed", "false"),
        &part(OLD, "completed", "false"),
    ));
    assert_eq!(
        state(&[older.clone(), thumbs_up.clone()], CODEX),
        GitHubReviewBotState::NotStarted
    );
    assert_eq!(
        state(&[older, eyes.clone()], CODEX),
        GitHubReviewBotState::Working
    );
    let running = commented(codex_comment(
        &part(HEAD, "completed", "false"),
        &part(HEAD, "running", "null"),
    ));
    assert_eq!(
        state(&[running, thumbs_up.clone()], CODEX),
        GitHubReviewBotState::Working
    );
    let clear = commented(codex_comment(
        &part(HEAD, "completed", "false"),
        &part(HEAD, "completed", "false"),
    ));
    assert_eq!(state(&[clear, eyes], CODEX), GitHubReviewBotState::Clear);
    let malformed = commented("<!-- codex-review-state:v1 nope -->".to_string());
    assert_eq!(
        state(&[malformed, thumbs_up], CODEX),
        GitHubReviewBotState::NotStarted
    );
}

#[test]
fn codex_without_a_valid_state_comment_never_finishes() {
    let review = reviewed(CODEX, IMPORTED_REVIEW, HEAD);
    let thumbs_up = reacted(CODEX, GitHubBotReaction::ThumbsUp, PUSHED_AT + 1);
    assert_eq!(
        state(&[review.clone(), thumbs_up.clone()], CODEX),
        GitHubReviewBotState::NotStarted
    );
    assert_eq!(
        state(
            &[
                review,
                thumbs_up,
                reacted(CODEX, GitHubBotReaction::Eyes, PUSHED_AT + 1)
            ],
            CODEX
        ),
        GitHubReviewBotState::Working
    );
    assert_eq!(
        state(&[reviewed(GREPTILE, IMPORTED_REVIEW, HEAD)], GREPTILE),
        GitHubReviewBotState::Commented
    );
}

#[test]
fn a_required_bot_that_never_starts_on_the_requested_head_stops_holding_after_the_deadline() {
    let requested = GitHubReviewRequest {
        head_oid: HEAD.to_string(),
        at_unix: PUSHED_AT,
    };
    let deadline = PUSHED_AT + REVIEW_BOT_START_DEADLINE_SECS;
    let state_at = |signals: &[GitHubReviewBotSignal], request: &GitHubReviewRequest, now| {
        github_review_bot_statuses(
            &[bot(CODEX, true)],
            signals,
            HEAD,
            Some(PUSHED_AT),
            ImportedReviews::default(),
            Some(request),
            now,
        )[0]
        .state
    };
    assert_eq!(
        state_at(&[], &requested, deadline - 1),
        GitHubReviewBotState::NotStarted
    );
    assert_eq!(
        state_at(&[], &requested, deadline),
        GitHubReviewBotState::TimedOut
    );
    let same_second_eyes = reacted(CODEX, GitHubBotReaction::Eyes, PUSHED_AT);
    assert_eq!(
        state_at(
            std::slice::from_ref(&same_second_eyes),
            &requested,
            deadline
        ),
        GitHubReviewBotState::Working
    );
    let head_review = reviewed(CODEX, IMPORTED_REVIEW, HEAD);
    assert_eq!(
        state_at(std::slice::from_ref(&head_review), &requested, deadline),
        GitHubReviewBotState::NotStarted
    );
    let stale_eyes = reacted(CODEX, GitHubBotReaction::Eyes, PUSHED_AT - 1);
    assert_eq!(
        state_at(std::slice::from_ref(&stale_eyes), &requested, deadline),
        GitHubReviewBotState::TimedOut
    );
    let eyes = reacted(CODEX, GitHubBotReaction::Eyes, deadline + 60);
    assert_eq!(
        state_at(std::slice::from_ref(&eyes), &requested, deadline + 3_600),
        GitHubReviewBotState::Working
    );
    let running = commented(codex_comment(
        &part(HEAD, "running", "null"),
        &part(HEAD, "running", "null"),
    ));
    assert_eq!(
        state_at(&[running], &requested, deadline + 3_600),
        GitHubReviewBotState::Working
    );
    let earlier_head = GitHubReviewRequest {
        head_oid: OLD.to_string(),
        at_unix: 0,
    };
    assert_eq!(
        state_at(&[], &earlier_head, deadline),
        GitHubReviewBotState::NotStarted
    );
}

fn reviews(
    bots: Vec<GitHubReviewBot>,
    states: &[(&str, GitHubReviewBotState)],
) -> RequestBotReviews {
    RequestBotReviews {
        bots,
        statuses: states
            .iter()
            .map(|(login, state)| GitHubReviewBotStatus {
                login: login.to_string(),
                head_oid: HEAD.to_string(),
                state: *state,
            })
            .collect(),
        open_finding_authors: Vec::new(),
        pull_requests_open: true,
    }
}

#[test]
fn required_bots_gate_full_view_requests_on_the_current_head_and_open_findings() {
    let views = views_with_agent();
    let full = views.full().clone();
    let outcome =
        |reviews: &RequestBotReviews| request_reviews_outcome(&full, HEAD, &views, reviews);
    use GitHubReviewBotState::*;

    let optional = reviews(vec![bot(GREPTILE, false)], &[]);
    assert_eq!(outcome(&optional), RequestReviewsOutcome::Clear);
    let optional_findings = RequestBotReviews {
        open_finding_authors: vec![GREPTILE.to_string()],
        ..optional
    };
    assert_eq!(outcome(&optional_findings), RequestReviewsOutcome::Clear);

    let bots = || vec![bot(CODEX, true), bot(GREPTILE, false)];
    assert_eq!(
        outcome(&reviews(bots(), &[(GREPTILE, Clear)])),
        RequestReviewsOutcome::Pending
    );
    assert_eq!(
        outcome(&reviews(bots(), &[(CODEX, Working)])),
        RequestReviewsOutcome::Pending
    );
    assert_eq!(
        outcome(&reviews(bots(), &[(CODEX, Commented)])),
        RequestReviewsOutcome::Clear
    );
    assert_eq!(
        outcome(&reviews(bots(), &[(CODEX, Clear)])),
        RequestReviewsOutcome::Clear
    );
    assert_eq!(
        outcome(&reviews(bots(), &[(CODEX, TimedOut)])),
        RequestReviewsOutcome::Clear
    );
    let stale = reviews(bots(), &[(CODEX, Clear)]);
    assert_eq!(
        request_reviews_outcome(&full, OLD, &views, &stale),
        RequestReviewsOutcome::Pending
    );

    let findings = |author: &str| RequestBotReviews {
        open_finding_authors: vec![author.to_string()],
        ..reviews(bots(), &[(CODEX, Clear)])
    };
    assert_eq!(
        outcome(&findings("GREPTILE-APPS[bot]")),
        RequestReviewsOutcome::FindingsOpen
    );
    assert_eq!(outcome(&findings("octocat")), RequestReviewsOutcome::Clear);
    assert_eq!(
        request_reviews_outcome(&agent(), HEAD, &views, &findings(GREPTILE)),
        RequestReviewsOutcome::Clear
    );
}

#[test]
fn required_bots_hold_nothing_while_the_repository_opens_no_pull_requests_for_them() {
    let views = views_with_agent();
    let closed = RequestBotReviews {
        pull_requests_open: false,
        open_finding_authors: vec![CODEX.to_string()],
        ..reviews(vec![bot(CODEX, true)], &[])
    };
    assert!(!closed.enforced());
    assert_eq!(
        request_reviews_outcome(views.full(), HEAD, &views, &closed),
        RequestReviewsOutcome::Clear
    );
    let open = RequestBotReviews {
        pull_requests_open: true,
        ..closed
    };
    assert!(open.enforced());
    assert_eq!(
        request_reviews_outcome(views.full(), HEAD, &views, &open),
        RequestReviewsOutcome::FindingsOpen
    );
    assert!(!reviews(vec![bot(CODEX, false)], &[]).enforced());
}

#[test]
fn a_finished_review_counts_only_once_scope_imported_it() {
    let review = reviewed(GREPTILE, 21, HEAD);
    assert_eq!(
        state_after_imports(std::slice::from_ref(&review), GREPTILE, &[]),
        GitHubReviewBotState::Working
    );
    assert_eq!(
        state_after_imports(
            &[
                review.clone(),
                reacted(GREPTILE, GitHubBotReaction::ThumbsUp, PUSHED_AT)
            ],
            GREPTILE,
            &[]
        ),
        GitHubReviewBotState::Working
    );
    assert_eq!(
        state_after_imports(
            &[review.clone(), reviewed(GREPTILE, 22, HEAD)],
            GREPTILE,
            &[21]
        ),
        GitHubReviewBotState::Working
    );
    assert_eq!(
        state_after_imports(&[review, reviewed(GREPTILE, 23, OLD)], GREPTILE, &[21]),
        GitHubReviewBotState::Commented
    );
}

#[test]
fn codex_unresolved_findings_wait_for_their_review_to_be_imported() {
    let unresolved = commented(codex_comment(
        &part(HEAD, "completed", "true"),
        &part(HEAD, "completed", "false"),
    ));
    assert_eq!(
        state_after_imports(std::slice::from_ref(&unresolved), CODEX, &[]),
        GitHubReviewBotState::Working
    );
    let review = reviewed(CODEX, 31, HEAD);
    assert_eq!(
        state_after_imports(&[unresolved.clone(), review.clone()], CODEX, &[]),
        GitHubReviewBotState::Working
    );
    assert_eq!(
        state_after_imports(&[unresolved, review.clone()], CODEX, &[31]),
        GitHubReviewBotState::Commented
    );
    let clean = commented(codex_comment(
        &part(HEAD, "completed", "false"),
        &part(HEAD, "completed", "false"),
    ));
    assert_eq!(
        state_after_imports(std::slice::from_ref(&clean), CODEX, &[]),
        GitHubReviewBotState::Clear
    );
    assert_eq!(
        state_after_imports(&[clean, review], CODEX, &[]),
        GitHubReviewBotState::Working
    );
}

#[test]
fn codex_unresolved_findings_scope_already_holds_open_need_no_head_review() {
    let finished_head_with_earlier_findings_open = commented(codex_comment(
        &part(HEAD, "completed", "true"),
        &part(OLD, "completed", "null"),
    ));
    let earlier_review = reviewed(CODEX, 41, OLD);
    let signals = [finished_head_with_earlier_findings_open, earlier_review];
    assert_eq!(
        state_holding(&signals, CODEX, &[41], &[CODEX.to_string()]),
        GitHubReviewBotState::Commented
    );
    assert_eq!(
        state_holding(&signals, CODEX, &[41], &["octocat".to_string()]),
        GitHubReviewBotState::Working
    );
    assert_eq!(
        state_holding(&signals, CODEX, &[41], &[]),
        GitHubReviewBotState::Working
    );
}

#[test]
fn codex_unresolved_findings_resolved_in_scope_stop_holding_only_while_codex_last_reviewed_the_head_clean()
 {
    const RECEIPT_AT: u64 = PUSHED_AT + 100;
    let summary_at = |written_at_unix| {
        commented_at(
            codex_comment(
                &part(HEAD, "completed", "true"),
                &part(OLD, "completed", "null"),
            ),
            written_at_unix,
        )
    };
    let earlier_review = reviewed(CODEX, 41, OLD);
    let state_after = |summary_written_at: u64, receipt: &str| {
        state_holding(
            &[
                summary_at(summary_written_at),
                earlier_review.clone(),
                commented_at(codex_receipt(receipt), RECEIPT_AT),
            ],
            CODEX,
            &[41],
            &[],
        )
    };
    for (summary_written_at, receipt) in [
        (RECEIPT_AT + 2, &HEAD[..10]),
        (RECEIPT_AT + 30, &HEAD[..10]),
        (RECEIPT_AT - 1, HEAD),
    ] {
        assert_eq!(
            state_after(summary_written_at, receipt),
            GitHubReviewBotState::Commented,
            "{summary_written_at} {receipt}"
        );
    }
    for (summary_written_at, receipt) in [
        (RECEIPT_AT + 31, &HEAD[..10]),
        (RECEIPT_AT + 120, HEAD),
        (RECEIPT_AT + 2, &OLD[..10]),
        (RECEIPT_AT + 2, &HEAD[..6]),
        (RECEIPT_AT + 2, "1196D9CA5D"),
        (RECEIPT_AT + 2, ""),
    ] {
        assert_eq!(
            state_after(summary_written_at, receipt),
            GitHubReviewBotState::Working,
            "{summary_written_at} {receipt}"
        );
    }
    assert_eq!(
        state_holding(
            &[
                summary_at(RECEIPT_AT + 2),
                earlier_review,
                commented_at("<!-- codex-review-receipt:v1 -->".to_string(), RECEIPT_AT),
            ],
            CODEX,
            &[41],
            &[],
        ),
        GitHubReviewBotState::Working
    );
}

#[test]
fn only_a_succeeded_push_of_the_head_says_when_it_reached_github() {
    use crate::requests::{GitHubBranch, GitHubPush, GitHubPushDestination, GitHubPushState};
    let push = |state, target_oid: &str| GitHubPush {
        id: "github_push_1".into(),
        repo_id: "owner/repo".into(),
        branch: GitHubBranch::Request("req_1".into()),
        target_oid: Some(target_oid.into()),
        destination: GitHubPushDestination {
            installation_id: 1,
            github_repository_id: 2,
            github_full_name: "octo/repo".into(),
        },
        state,
        attempts: 1,
        last_error: None,
        updated_at_unix: PUSHED_AT,
    };
    assert_eq!(
        push(GitHubPushState::Succeeded, HEAD).delivered_at(HEAD),
        Some(PUSHED_AT)
    );
    for (state, target_oid) in [
        (GitHubPushState::Queued, HEAD),
        (GitHubPushState::Running, HEAD),
        (GitHubPushState::Failed, HEAD),
        (GitHubPushState::Succeeded, OLD),
    ] {
        assert_eq!(
            push(state, target_oid).delivered_at(HEAD),
            None,
            "{state:?}"
        );
    }
}
