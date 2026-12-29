macro_rules! define_route {
    (@arg_type) => { &str };
    (@arg_type $ty:ty) => { $ty };
    ($constant:ident, $path:literal $(, $builder:ident($($arg:ident $(: $ty:ty)?),* $(,)?))?) => {
        pub const $constant: &str = $path;
        $(pub fn $builder($($arg: define_route!(@arg_type $($ty)?)),*) -> String {
            format!($path, $($arg = path_segment(&$arg.to_string())),*)
        })?
    };
}

macro_rules! routes {
    (
        exported { $($constant:ident = $path:literal => $web:literal
            $(, $builder:ident($($arg:ident $(: $ty:ty)?),* $(,)?))?;)* }
        internal { $($internal:ident = $internal_path:literal
            $(, $internal_builder:ident($($internal_arg:ident $(: $internal_ty:ty)?),* $(,)?))?;)* }
    ) => {
        $(define_route!($constant, $path $(, $builder($($arg $(: $ty)?),*))?);)*
        $(define_route!(
            $internal, $internal_path $(, $internal_builder($($internal_arg $(: $internal_ty)?),*))?
        );)*
        pub const WEB_ROUTE_TEMPLATES: &[(&str, &str)] = &[$(($web, $constant)),*];
        pub const ROUTE_TEMPLATES: &[&str] = &[$($constant,)* $($internal,)*];
    };
}

routes! {
    exported {
        ACCOUNT = "/v1/account" => "account";
        ACCOUNT_AGENTS = "/v1/account/agents" => "accountAgents";
        ACCOUNT_THEME = "/v1/account/theme" => "accountTheme";
        ACCOUNT_SESSION = "/v1/session" => "accountSession";
        CLI_DEVICE_LOGIN_COMPLETE = "/v1/cli/device-login/{user_code}/complete"
            => "cliDeviceLoginComplete";
        CLI_BROWSER_LOGIN_COMPLETE = "/v1/cli/browser-login/{request_id}/complete"
            => "cliBrowserLoginComplete";
        CLI_EXCHANGE_GRANTS = "/v1/cli/exchange-grants" => "cliExchangeGrants";
        CLI_SESSIONS = "/v1/cli/sessions" => "cliSessions";
        CLI_SESSION_BY_ID = "/v1/cli/sessions/{session_id}" => "cliSessionById";
        REPOS = "/v1/repos" => "repos";
        OWNER_REPOSITORIES = "/v1/users/{handle}/repos"
            => "ownerRepositories", owner_repositories(handle);
        REPO = "/v1/repos/{owner}/{repo}" => "repo", repo(owner, repo);
        REPO_HOME = "/v1/repos/{owner}/{repo}/home/{target}" => "repoHome", repo_home(owner, repo, target);
        REPO_THEME = "/v1/repos/{owner}/{repo}/theme/{target}" => "repoTheme", repo_theme(owner, repo, target);
        REPO_CONFIG = "/v1/repos/{owner}/{repo}/config" => "repoConfig", repo_config(owner, repo);
        REPO_VISIBILITY_POLICY = "/v1/repos/{owner}/{repo}/visibility-policy" => "repoVisibilityPolicy", repo_visibility_policy(owner, repo);
        REPO_VISIBILITY_PREVIEW = "/v1/repos/{owner}/{repo}/visibility-requests/preview" => "repoVisibilityPreview", repo_visibility_preview(owner, repo);
        REPO_VISIBILITY_REQUESTS = "/v1/repos/{owner}/{repo}/visibility-requests" => "repoVisibilityRequests", repo_visibility_requests(owner, repo);
        REPO_VISIBILITY_DECISION = "/v1/repos/{owner}/{repo}/visibility-requests/{request_id}/decision" => "repoVisibilityDecision", repo_visibility_decision(owner, repo, request_id);
        REPO_METADATA = "/v1/repos/{owner}/{repo}/metadata" => "repoMetadata";
        REPO_GITHUB = "/v1/repos/{owner}/{repo}/github" => "repoGitHub";
        REPO_GITHUB_AUTHORIZE = "/v1/repos/{owner}/{repo}/github/authorize" => "repoGitHubAuthorize";
        REPO_GITHUB_REQUIRED_CHECKS = "/v1/repos/{owner}/{repo}/github/required-checks"
            => "repoGitHubRequiredChecks";
        REPO_GITHUB_REVIEW_BOTS = "/v1/repos/{owner}/{repo}/github/review-bots"
            => "repoGitHubReviewBots";
        REPO_GITHUB_REVIEW_BOT_PULL_REQUESTS = "/v1/repos/{owner}/{repo}/github/review-bot-pull-requests"
            => "repoGitHubReviewBotPullRequests";
        REPO_GITHUB_REVIEW_REQUEST_COMMENT = "/v1/repos/{owner}/{repo}/github/review-request-comment"
            => "repoGitHubReviewRequestComment";
        REPO_GITHUB_PUBLIC_CONFIRMATION = "/v1/repos/{owner}/{repo}/github/public-confirmation"
            => "repoGitHubPublicConfirmation";
        REPO_GITHUB_CONNECTION_TEST = "/v1/repos/{owner}/{repo}/github/connection-test"
            => "repoGitHubConnectionTest";
        REPO_GITHUB_CHECKS = "/v1/repos/{owner}/{repo}/github/checks" => "repoGitHubChecks";
        REPO_GITHUB_MAIN_PUBLICATION = "/v1/repos/{owner}/{repo}/github/main-publication"
            => "repoGitHubMainPublication";
        REPO_GITHUB_MAIN_SYNC = "/v1/repos/{owner}/{repo}/github/main-sync"
            => "repoGitHubMainSync";
        REPO_GITHUB_WORKFLOW_RUNS = "/v1/repos/{owner}/{repo}/github/workflow-runs"
            => "repoGitHubWorkflowRuns";
        REPO_GITHUB_WORKFLOW_NAMES = "/v1/repos/{owner}/{repo}/github/workflow-names"
            => "repoGitHubWorkflowNames";
        REPO_GITHUB_WORKFLOW_RUN = "/v1/repos/{owner}/{repo}/github/workflow-runs/{run_id}"
            => "repoGitHubWorkflowRun";
        REPO_GITHUB_WORKFLOW_JOB_LOG = "/v1/repos/{owner}/{repo}/github/workflow-runs/{run_id}/jobs/{job_id}/log"
            => "repoGitHubWorkflowJobLog";
        REPO_GITHUB_RUN_IMPORT = "/v1/repos/{owner}/{repo}/github/run-import"
            => "repoGitHubRunImport";
        REPO_GITHUB_ISSUE_IMPORT = "/v1/repos/{owner}/{repo}/github/issue-import"
            => "repoGitHubIssueImport";
        GITHUB_SETUP = "/v1/github/setup" => "githubSetup";
        GITHUB_IMPORT = "/v1/github/import" => "githubImport";
        GITHUB_IMPORT_AUTHORIZE = "/v1/github/import/authorize" => "githubImportAuthorize";
        REPO_DEPENDENCY_FILE = "/v1/repos/{owner}/{repo}/dependencies/file"
            => "repoDependencyFile", repo_dependency_file(owner, repo);
        REPO_DEPENDENCY_CLOSURE = "/v1/repos/{owner}/{repo}/dependencies/closure"
            => "repoDependencyClosure", repo_dependency_closure(owner, repo);
        REPO_DEPENDENCY_REACHABILITY = "/v1/repos/{owner}/{repo}/dependencies/reachability"
            => "repoDependencyReachability", repo_dependency_reachability(owner, repo);
        REPO_DEPENDENCY_WHAT_IF = "/v1/repos/{owner}/{repo}/dependencies/what-if"
            => "repoDependencyWhatIf", repo_dependency_what_if(owner, repo);
        REPO_DEPENDENCY_PROJECTIONS = "/v1/repos/{owner}/{repo}/dependencies/projections"
            => "repoDependencyProjections", repo_dependency_projections(owner, repo);
        REPO_VIEW_DEPENDENCY_FILE = "/v1/repos/{owner}/{repo}/views/{view}/dependencies/file"
            => "repoViewDependencyFile", repo_view_dependency_file(owner, repo, view);
        REPO_PUSH_INTENTS = "/v1/repos/{owner}/{repo}/push-intents"
            => "repoPushIntents", repo_push_intents(owner, repo);
        REPO_REQUESTS = "/v1/repos/{owner}/{repo}/requests"
            => "repoRequests", repo_requests(owner, repo);
        REPO_REQUEST_QUEUE = "/v1/repos/{owner}/{repo}/requests/queue"
            => "repoRequestQueue", repo_request_queue(owner, repo);
        REPO_REQUEST_QUEUE_BOOTSTRAP = "/v1/repos/{owner}/{repo}/requests/queue/bootstrap"
            => "repoRequestQueueBootstrap";
        REPO_REQUEST_BACKLOG = "/v1/repos/{owner}/{repo}/requests/backlog" => "repoRequestBacklog";
        REPO_REQUEST_ASKS = "/v1/repos/{owner}/{repo}/requests/asks"
            => "repoRequestAsks", repo_request_asks(owner, repo);
        REPO_REQUEST_ATTENTION = "/v1/repos/{owner}/{repo}/requests/{request_id}/attention"
            => "repoRequestAttention", repo_request_attention(owner, repo, request_id);
        REPO_REQUEST = "/v1/repos/{owner}/{repo}/requests/{request_id}"
            => "repoRequest", repo_request(owner, repo, request_id);
        REPO_REQUEST_CHILDREN = "/v1/repos/{owner}/{repo}/requests/{request_id}/children" => "repoRequestChildren";
        REPO_REQUEST_STATE = "/v1/repos/{owner}/{repo}/requests/{request_id}/state"
            => "repoRequestState", repo_request_state(owner, repo, request_id);
        REPO_REQUEST_PRESENTATION = "/v1/repos/{owner}/{repo}/requests/{request_id}/presentation"
            => "repoRequestPresentation", repo_request_presentation(owner, repo, request_id);
        REPO_REQUEST_SUBMIT = "/v1/repos/{owner}/{repo}/requests/{request_id}/submit"
            => "repoRequestSubmit", repo_request_submit(owner, repo, request_id);
        REPO_REQUEST_MERGE = "/v1/repos/{owner}/{repo}/requests/{request_id}/merge"
            => "repoRequestMerge", repo_request_merge(owner, repo, request_id);
        REPO_REQUEST_REOPEN = "/v1/repos/{owner}/{repo}/requests/{request_id}/reopen"
            => "repoRequestReopen", repo_request_reopen(owner, repo, request_id);
        REPO_REQUEST_AUTO_MERGE = "/v1/repos/{owner}/{repo}/requests/{request_id}/auto-merge"
            => "repoRequestAutoMerge", repo_request_auto_merge(owner, repo, request_id);
        REPO_REQUEST_CHECKS = "/v1/repos/{owner}/{repo}/requests/{request_id}/checks"
            => "repoRequestChecks", repo_request_checks(owner, repo, request_id);
        REPO_REQUEST_CHECKS_APPROVE = "/v1/repos/{owner}/{repo}/requests/{request_id}/checks/approve"
            => "repoRequestChecksApprove", repo_request_checks_approve(owner, repo, request_id);
        REPO_REQUEST_DEPENDENCIES = "/v1/repos/{owner}/{repo}/requests/{request_id}/dependencies"
            => "repoRequestDependencies", repo_request_dependencies(owner, repo, request_id);
        REPO_REQUEST_WORK = "/v1/repos/{owner}/{repo}/requests/{request_id}/work"
            => "repoRequestWork", repo_request_work(owner, repo, request_id);
        REPO_REQUEST_CHANGE = "/v1/repos/{owner}/{repo}/requests/{request_id}/change"
            => "repoRequestChange", repo_request_change(owner, repo, request_id);
        REPO_REQUEST_LINKS = "/v1/repos/{owner}/{repo}/requests/{request_id}/links"
            => "repoRequestLinks", repo_request_links(owner, repo, request_id);
        REPO_REQUEST_RATINGS = "/v1/repos/{owner}/{repo}/requests/{request_id}/ratings"
            => "repoRequestRatings", repo_request_ratings(owner, repo, request_id);
        REPO_REQUEST_INVITEES = "/v1/repos/{owner}/{repo}/requests/{request_id}/invitees"
            => "repoRequestInvitees", repo_request_invitees(owner, repo, request_id);
        REPO_REQUEST_INVITEES_ME = "/v1/repos/{owner}/{repo}/requests/{request_id}/invitees/me"
            => "repoRequestInviteesMe", repo_request_invitees_me(owner, repo, request_id);
        REPO_REQUEST_ATTACHMENTS = "/v1/repos/{owner}/{repo}/requests/{request_id}/attachments"
            => "repoRequestAttachments", repo_request_attachments(owner, repo, request_id);
        REPO_REQUEST_ATTACHMENT_LIMITS = "/v1/repos/{owner}/{repo}/requests/{request_id}/attachments/limits"
            => "repoRequestAttachmentLimits",
            repo_request_attachment_limits(owner, repo, request_id);
        REPO_REQUEST_ATTACHMENT_PREPARE = "/v1/repos/{owner}/{repo}/requests/{request_id}/attachments/prepare"
            => "repoRequestAttachmentPrepare",
            repo_request_attachment_prepare(owner, repo, request_id);
        REPO_REQUEST_ATTACHMENT = "/v1/repos/{owner}/{repo}/requests/{request_id}/attachments/{attachment_id}"
            => "repoRequestAttachment",
            repo_request_attachment(owner, repo, request_id, attachment_id);
        REPO_REQUEST_ATTACHMENT_FINISH = "/v1/repos/{owner}/{repo}/requests/{request_id}/attachments/{attachment_id}/finish"
            => "repoRequestAttachmentFinish",
            repo_request_attachment_finish(
                owner: &str,
                repo: &str,
                request_id: &str,
                attachment_id: &str,
            );
        REPO_REQUEST_ATTACHMENT_RETRY = "/v1/repos/{owner}/{repo}/requests/{request_id}/attachments/{attachment_id}/retry"
            => "repoRequestAttachmentRetry",
            repo_request_attachment_retry(
                owner: &str,
                repo: &str,
                request_id: &str,
                attachment_id: &str,
            );
        REPO_REQUEST_ATTACHMENT_ORIGINAL = "/v1/repos/{owner}/{repo}/requests/{request_id}/attachments/{attachment_id}/original"
            => "repoRequestAttachmentOriginal",
            repo_request_attachment_original(
                owner: &str,
                repo: &str,
                request_id: &str,
                attachment_id: &str,
            );
        REPO_REQUEST_ATTACHMENT_DERIVATIVE = "/v1/repos/{owner}/{repo}/requests/{request_id}/attachments/{attachment_id}/derivatives/{derivative_id}"
            => "repoRequestAttachmentDerivative",
            repo_request_attachment_derivative(
                owner: &str,
                repo: &str,
                request_id: &str,
                attachment_id: &str,
                derivative_id: &str,
            );
        REPO_FILES = "/v1/repos/{owner}/{repo}/files" => "repoFiles";
        REPO_FILE_CONTENT = "/v1/repos/{owner}/{repo}/files/content" => "repoFileContent";
        REPO_LANGUAGES = "/v1/repos/{owner}/{repo}/languages" => "repoLanguages";
        REPO_REQUEST_REVISION_CONTEXT = "/v1/repos/{owner}/{repo}/requests/{request_id}/revision-context"
            => "repoRequestRevisionContext", repo_request_revision_context(owner, repo, request_id);
        REPO_REQUEST_REVISION_FILE_DIFF = "/v1/repos/{owner}/{repo}/requests/{request_id}/changes/{revision_id}/file-diff"
            => "repoRequestRevisionFileDiff",
            repo_request_revision_file_diff(owner, repo, request_id, revision_id);
        REPO_REQUEST_REVISIONS = "/v1/repos/{owner}/{repo}/requests/{request_id}/changes"
            => "repoRequestRevisions", repo_request_revisions(owner, repo, request_id);
        REPO_REQUEST_REVISION_COMMIT_FILE_DIFF = "/v1/repos/{owner}/{repo}/requests/{request_id}/changes/{revision_id}/commits/{commit_oid}/file-diff"
            => "repoRequestRevisionCommitFileDiff",
            repo_request_revision_commit_file_diff(
                owner: &str,
                repo: &str,
                request_id: &str,
                revision_id: &str,
                commit_oid: &str,
            );
        REPO_REQUEST_DISCUSSIONS = "/v1/repos/{owner}/{repo}/requests/{request_id}/timeline"
            => "repoRequestDiscussions";
        REPO_REQUEST_DISCUSSION_CHANGES = "/v1/repos/{owner}/{repo}/requests/{request_id}/timeline/changes"
            => "repoRequestDiscussionChanges";
        REPO_REQUEST_DISCUSSION_REPLIES = "/v1/repos/{owner}/{repo}/requests/{request_id}/threads/{discussion_id}/replies"
            => "repoRequestDiscussionReplies";
        REPO_REQUEST_DISCUSSION_RESOLVE = "/v1/repos/{owner}/{repo}/requests/{request_id}/threads/{discussion_id}/resolve"
            => "repoRequestDiscussionResolve";
        REPO_REQUEST_DISCUSSION_REOPEN = "/v1/repos/{owner}/{repo}/requests/{request_id}/threads/{discussion_id}/reopen"
            => "repoRequestDiscussionReopen";
        REPO_REQUEST_DISCUSSION_REOPEN_AND_REPLY = "/v1/repos/{owner}/{repo}/requests/{request_id}/threads/{discussion_id}/reopen-and-reply"
            => "repoRequestDiscussionReopenAndReply";
        REPO_REQUEST_DISCUSSION_READ = "/v1/repos/{owner}/{repo}/requests/{request_id}/threads/{discussion_id}/read"
            => "repoRequestDiscussionRead";
        REPO_REQUEST_ACTIVITY = "/v1/repos/{owner}/{repo}/requests/{request_id}/activity"
            => "repoRequestActivity";
        REPO_EVENTS = "/v1/repos/{owner}/{repo}/events" => "repoEvents";
        REPO_HISTORY = "/v1/repos/{owner}/{repo}/history" => "repoHistory", repo_history(owner, repo);
        REPO_HISTORY_ENTRY = "/v1/repos/{owner}/{repo}/history/{entry_id}" => "repoHistoryEntry";
        REPO_HISTORY_ENTRY_FILE_DIFF = "/v1/repos/{owner}/{repo}/history/{entry_id}/file-diff"
            => "repoHistoryEntryFileDiff";
        REPO_MEMBERS = "/v1/repos/{owner}/{repo}/members" => "repoMembers";
        REPO_INVITES = "/v1/repos/{owner}/{repo}/invites" => "repoInvites";
        REPO_INVITE = "/v1/repos/{owner}/{repo}/invites/{invite_id}" => "repoInvite";
        REPO_INVITE_LINKS = "/v1/repos/{owner}/{repo}/invites/{invite_id}/links" => "repoInviteLinks";
        REPO_INVITE_EMAILS = "/v1/repos/{owner}/{repo}/invites/{invite_id}/emails" => "repoInviteEmails";
        REPO_MEMBER = "/v1/repos/{owner}/{repo}/members/{member_user_id}" => "repoMember";
        REPOSITORY_INVITE = "/v1/repository-invites/{token}" => "repositoryInvite";
        REPOSITORY_INVITE_ACCEPT = "/v1/repository-invites/{token}/accept" => "repositoryInviteAccept";
        GIT_REPO = "/git/{view}/{org}/{repo}" => "gitRepo", git_repo(view, org, repo);
    }
    internal {
        HEALTH = "/healthz";
        READINESS = "/readyz";
        MCP = "/mcp";
        MCP_PROTECTED_RESOURCE_METADATA = "/.well-known/oauth-protected-resource/mcp";
        CLI_DOWNLOAD = "/cli/downloads/{release}/{artifact}", cli_download(release, artifact);
        CLI_BROWSER_LOGIN = "/v1/cli/browser-login";
        CLI_BROWSER_LOGIN_EXCHANGE = "/v1/cli/browser-login/{request_id}/exchange",
            cli_browser_login_exchange(request_id);
        CLI_DEVICE_LOGIN = "/v1/cli/device-login";
        CLI_DEVICE_LOGIN_POLL = "/v1/cli/device-login/{device_code}/poll",
            cli_device_login_poll(device_code);
        CLI_EXCHANGE_GRANTS_EXCHANGE = "/v1/cli/exchange-grants/exchange";
        CLI_SESSION = "/v1/cli/session";
        CLI_SESSION_ROTATION = "/v1/cli/session/rotation";
        GITHUB_WEBHOOKS = "/v1/github/webhooks";
        MEDIA_UPLOAD_PART = "/v1/uploads/{upload_id}/parts/{part_number}",
            media_upload_part(upload_id, part_number: u32);
        GIT_INFO_REFS = "/git/{view}/{org}/{repo}/info/refs";
        GIT_RECEIVE_PACK = "/git/{view}/{org}/{repo}/git-receive-pack";
        GIT_UPLOAD_PACK = "/git/{view}/{org}/{repo}/git-upload-pack";
        VCS_OPEN = "/vcs/v1/{view}/{owner}/{repo}/open", vcs_open(view, owner, repo);
        VCS_SYNC = "/vcs/v1/{view}/{owner}/{repo}/sync", vcs_sync(view, owner, repo);
        VCS_PREPARE = "/vcs/v1/{view}/{owner}/{repo}/prepare", vcs_prepare(view, owner, repo);
        VCS_APPLY = "/vcs/v1/{view}/{owner}/{repo}/apply", vcs_apply(view, owner, repo);
        VCS_SLAB = "/vcs/v1/{view}/{owner}/{repo}/slabs/{zone}/{slab_id}",
            vcs_slab(view, owner, repo, zone, slab_id);
        VCS_OBJECTS = "/vcs/v1/{view}/{owner}/{repo}/objects", vcs_objects(view, owner, repo);
        VCS_REQUEST_REVISIONS = "/vcs/v1/{view}/{owner}/{repo}/requests/{request_id}/revisions",
            vcs_request_revisions(view, owner, repo, request_id);
        REPO_REQUEST_REVISION_FILE_DIFFS = "/v1/repos/{owner}/{repo}/requests/{request_id}/changes/{revision_id}/file-diffs",
            repo_request_revision_file_diffs(owner, repo, request_id, revision_id);
        DEV_BENCH_CLI_SESSION = "/v1/dev/bench/cli-session";
        DEV_CLI_SESSION = "/v1/dev/cli-session/{handle}";
    }
}

pub fn repo_request_action(owner: &str, repo: &str, request_id: &str, action: &str) -> String {
    format!(
        "{}/{}",
        repo_request(owner, repo, request_id),
        path_segment(action)
    )
}

pub fn repo_request_discussion(
    owner: &str,
    repo: &str,
    request_id: &str,
    discussion_id: &str,
) -> String {
    format!(
        "{}/threads/{}",
        repo_request(owner, repo, request_id),
        path_segment(discussion_id)
    )
}

pub fn repo_request_discussion_action(
    owner: &str,
    repo: &str,
    request_id: &str,
    discussion_id: &str,
    action: &str,
) -> String {
    format!(
        "{}/{}",
        repo_request_discussion(owner, repo, request_id, discussion_id),
        path_segment(action)
    )
}

pub fn path_segment(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            )
        {
            encoded.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            #[expect(clippy::expect_used)]
            write!(encoded, "%{byte:02X}").expect("writing to a String cannot fail");
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_routes_encode_each_path_segment() {
        let routes = [
            (
                repo_request("an owner", "r/name", "request?#1"),
                "/v1/repos/an%20owner/r%2Fname/requests/request%3F%231",
            ),
            (
                repo_request_submit("an owner", "r/name", "request?#1"),
                "/v1/repos/an%20owner/r%2Fname/requests/request%3F%231/submit",
            ),
            (
                repo_request_merge("an owner", "r/name", "request?#1"),
                "/v1/repos/an%20owner/r%2Fname/requests/request%3F%231/merge",
            ),
            (
                repo_request_auto_merge("an owner", "r/name", "request?#1"),
                "/v1/repos/an%20owner/r%2Fname/requests/request%3F%231/auto-merge",
            ),
            (
                repo_request_discussion_action(
                    "an owner",
                    "r/name",
                    "request?#1",
                    "thread/#1",
                    "reopen-and-reply",
                ),
                "/v1/repos/an%20owner/r%2Fname/requests/request%3F%231/threads/thread%2F%231/reopen-and-reply",
            ),
            (
                repo_request_revision_commit_file_diff(
                    "owner",
                    "repo",
                    "req/one",
                    "rev/old",
                    "commit?#1",
                ),
                "/v1/repos/owner/repo/requests/req%2Fone/changes/rev%2Fold/commits/commit%3F%231/file-diff",
            ),
            (
                repo_request_attachment_derivative(
                    "an owner",
                    "r/name",
                    "request?#1",
                    "attachment/#1",
                    "preview #1",
                ),
                "/v1/repos/an%20owner/r%2Fname/requests/request%3F%231/attachments/attachment%2F%231/derivatives/preview%20%231",
            ),
            (
                media_upload_part("upload/with space", 4),
                "/v1/uploads/upload%2Fwith%20space/parts/4",
            ),
            (
                cli_device_login_poll("code/with space"),
                "/v1/cli/device-login/code%2Fwith%20space/poll",
            ),
            (
                git_repo("agent", "an owner", "r/name"),
                "/git/agent/an%20owner/r%2Fname",
            ),
        ];
        for (actual, expected) in routes {
            assert_eq!(actual, expected);
        }
    }
}
