use super::git_segments::SeedPoolPack;
use crate::error::ApiError;
use scope_domain::{
    account::UserAccount,
    github::account::{GitHubAccount, GitHubAccountType},
    repository::access::RepositoryAccess,
    requests::{
        AttachRequestChangeFacts, AttachRequestChangeInput, CloseRequestInput,
        CloseRequestMutation, CreateRequestDiscussionInput, CreateRequestDiscussionReplyInput,
        EditRequestIdentityInput, EditRequestLinksInput, GitHubIssue, GitHubIssueComment,
        GitHubIssueComments, GitHubIssueImportResult, ImportGitHubIssueInput, NamedRequest,
        OpenNativeAskFacts, OpenNativeAskInput, OpenRequestFromAskFacts,
        RecordWorkingRequestUploadInput, Request, RequestActor, RequestActorRole, RequestCloseAs,
        RequestEvent, RequestWorkInput, attach_request_change, close_request,
        create_request_discussion, create_request_discussion_reply, edit_request_identity,
        edit_request_links, import_github_issue, open_native_ask_request,
        record_working_request_upload, start_request_work,
    },
    views::{ViewId, Views},
};
use scope_postgres::db::CatalogFixture;

pub(super) struct SeedAskedRequests {
    pub(super) public_main_oid: String,
    pub(super) draft_head_oid: String,
    pub(super) draft_pack: SeedPoolPack,
}

struct SeedAsk<'a> {
    id: &'a str,
    asker: (u64, &'static str),
    github_issue_number: u64,
    title: &'a str,
    text_markdown: &'a str,
    asked_at_unix: u64,
    comments: &'static [SeedComment],
    now_unix: u64,
}

struct SeedNativeAsk<'a> {
    id: &'a str,
    asker_user_id: &'a str,
    asker_role: RequestActorRole,
    view: ViewId,
    title: &'a str,
    text_markdown: &'a str,
    now_unix: u64,
}

struct SeedComment {
    id: u64,
    author: (u64, &'static str),
    body: &'static str,
    created_at_unix: u64,
}

const TOMASZ: (u64, &str) = (9_000_142, "tomasz-k");
const INES: (u64, &str) = (9_000_151, "ines-r");
const MAREK: (u64, &str) = (9_000_098, "marek-w");
const BACKLOG_PLACES: [&str; 9] = [
    "billing page",
    "retry log",
    "sign-in form",
    "settings page",
    "CSV export",
    "search results",
    "webhook list",
    "audit log",
    "invite dialog",
];
const BACKLOG_PROBLEMS: [&str; 6] = [
    "Keyboard focus gets lost in the",
    "Dark mode colors are wrong in the",
    "Text overflows at 320px in the",
    "Screen readers skip headings in the",
    "Timestamps ignore the time zone in the",
    "The loading state flickers in the",
];
const LOGIN_TIMEOUT_TEXT: &str = concat!(
    "On a slow connection the sign-in page gives up before the server answers. ",
    "I get “Session check failed” and have to reload.\n\n",
    "1. Throttle the network to Slow 3G in the browser’s dev tools.\n",
    "2. Open `/login` and submit valid credentials.\n",
    "3. Wait about 30 seconds.\n\n",
    "I expected sign-in to finish, or the page to keep waiting. The error appears at ",
    "exactly 30 seconds, even though the server responds at around 40.\n\n",
    "Version 2.14.1, Firefox on Linux.\n\n",
    "The same happens on a tethered phone connection, and a second attempt right after ",
    "the failure usually works because the session is already half set up.\n\n",
    "Raising the timeout would be enough for me. One retry before the error would be ",
    "better, since the server does answer in the end."
);
const LOGIN_TIMEOUT_COMMENTS: &[SeedComment] = &[
    SeedComment {
        id: 2_901_114_207,
        author: INES,
        body: concat!(
            "Same here on hotel wifi. The request in the network tab is still pending when ",
            "the error shows, so the page gives up before the server does."
        ),
        created_at_unix: 1_782_086_400,
    },
    SeedComment {
        id: 2_903_550_981,
        author: TOMASZ,
        body: concat!(
            "Confirmed on 2.14.2 as well. Setting `session.timeout_ms` to 60000 in the ",
            "config works around it for now."
        ),
        created_at_unix: 1_782_345_600,
    },
];
const CSV_HEADER_TEXT: &str = concat!(
    "Exporting the retry log to CSV writes the rows but not the header row, so the ",
    "columns have no names when the file opens in a spreadsheet.\n\n",
    "1. Open the retry log.\n",
    "2. Choose Export, then CSV.\n\n",
    "The first line of the file should name the columns."
);

pub(super) fn seed(
    catalog: &mut CatalogFixture,
    owner: &UserAccount,
    repo_id: &str,
    facts: SeedAskedRequests,
) -> Result<(), ApiError> {
    for seeded in [TOMASZ, INES, MAREK] {
        catalog.github_accounts.push(account(seeded)?);
    }
    facts.draft_pack.add_to(catalog);
    let views = Views::builtin();
    let access = RepositoryAccess::full_view_reader(&views);
    let actor = RequestActor {
        access: &access,
        is_invitee: false,
        views: &views,
    };

    let asked = opened(
        catalog,
        repo_id,
        SeedAsk {
            id: "req_demo_asked",
            asker: TOMASZ,
            github_issue_number: 142,
            title: "Login times out after 30 seconds on slow connections",
            text_markdown: LOGIN_TIMEOUT_TEXT,
            asked_at_unix: 1_782_000_000,
            comments: LOGIN_TIMEOUT_COMMENTS,
            now_unix: 1_790_000_600,
        },
    )?;
    discussed(catalog, asked.clone(), actor, &owner.id)?;
    backlog(catalog, repo_id)?;
    asked_natively(
        catalog,
        repo_id,
        SeedNativeAsk {
            id: "req_demo_asked_native_private",
            asker_user_id: &owner.id,
            asker_role: RequestActorRole::Owner,
            view: ViewId::private(),
            title: "Rotate the staging signing key before the next release",
            text_markdown: "The staging signing key is older than our rotation policy allows.",
            now_unix: 1_790_000_605,
        },
    )?;

    let taken = opened(
        catalog,
        repo_id,
        SeedAsk {
            id: "req_demo_asked_taken",
            asker: TOMASZ,
            github_issue_number: 97,
            title: "Rework sign-in for slow and offline networks",
            text_markdown: "Sign-in should queue while the network is down and finish when it returns.",
            asked_at_unix: 1_777_000_000,
            comments: &[],
            now_unix: 1_790_000_610,
        },
    )?;
    let taken = start_request_work(
        taken,
        actor,
        false,
        RequestWorkInput {
            request_id: "req_demo_asked_taken".to_string(),
            actor_user_id: owner.id.clone(),
            event_id: "event_req_demo_asked_taken_work_started".to_string(),
            now_unix: 1_790_000_611,
        },
    )?;
    saved(catalog, taken.request, [taken.event]);

    let draft = opened(
        catalog,
        repo_id,
        SeedAsk {
            id: "req_demo_asked_draft",
            asker: INES,
            github_issue_number: 151,
            title: "Export to CSV drops the header row",
            text_markdown: CSV_HEADER_TEXT,
            asked_at_unix: 1_785_000_000,
            comments: &[],
            now_unix: 1_790_000_620,
        },
    )?;
    let attached = attach_request_change(
        draft,
        actor,
        AttachRequestChangeFacts::default(),
        AttachRequestChangeInput {
            request_id: "req_demo_asked_draft".to_string(),
            actor_user_id: owner.id.clone(),
            name: "csv-header-row".to_string(),
            main_oid: facts.public_main_oid.clone(),
            event_id: "event_req_demo_asked_draft_change_attached".to_string(),
            now_unix: 1_790_000_621,
        },
    )?;
    let uploaded = record_working_request_upload(
        attached.request,
        actor,
        RecordWorkingRequestUploadInput {
            request_id: "req_demo_asked_draft".to_string(),
            actor_user_id: owner.id.clone(),
            expected_old_head_oid: None,
            new_head_oid: facts.draft_head_oid,
            now_unix: 1_790_000_622,
        },
    )?;
    let described = edit_request_identity(
        uploaded.request,
        actor,
        false,
        EditRequestIdentityInput {
            request_id: "req_demo_asked_draft".to_string(),
            actor_user_id: owner.id.clone(),
            event_id: "event_req_demo_asked_draft_identity_edited".to_string(),
            title: None,
            description_markdown: Some(
                "Writes the column names as the first line of every CSV export.".to_string(),
            ),
            expected_description_markdown: None,
            now_unix: 1_790_000_623,
        },
    )?;
    saved(
        catalog,
        described.request,
        [attached.event, described.event],
    );

    let declined = opened(
        catalog,
        repo_id,
        SeedAsk {
            id: "req_demo_asked_closed",
            asker: INES,
            github_issue_number: 104,
            title: "Billing page ignores the system theme",
            text_markdown: "The billing page stays light when the system theme is dark.",
            asked_at_unix: 1_779_000_000,
            comments: &[],
            now_unix: 1_790_000_630,
        },
    )?;
    closed(catalog, declined, &owner.id, RequestCloseAs::NotPlanned)?;

    for resolving_id in ["req_demo_ready", "req_demo_working", "req_demo_accepted"] {
        resolving(catalog, actor, &owner.id, resolving_id, &asked)?;
    }
    let fixed = opened(
        catalog,
        repo_id,
        SeedAsk {
            id: "req_demo_asked_fixed",
            asker: MAREK,
            github_issue_number: 88,
            title: "The docs do not say how to cut a release",
            text_markdown: "I could not find the release steps anywhere in the docs.",
            asked_at_unix: 1_776_000_000,
            comments: &[],
            now_unix: 1_790_000_700,
        },
    )?;
    let fixed_by = named(catalog, actor, &owner.id, "req_demo_accepted")?;
    closed(
        catalog,
        fixed,
        &owner.id,
        RequestCloseAs::Completed {
            fixed_by: Some(fixed_by),
        },
    )?;
    let duplicate = opened(
        catalog,
        repo_id,
        SeedAsk {
            id: "req_demo_asked_duplicate",
            asker: INES,
            github_issue_number: 105,
            title: "Billing settings stay light in dark mode",
            text_markdown: "The billing settings ignore the dark theme.",
            asked_at_unix: 1_780_000_000,
            comments: &[],
            now_unix: 1_790_000_710,
        },
    )?;
    let of = named(catalog, actor, &owner.id, "req_demo_backlog_1")?;
    closed(
        catalog,
        duplicate,
        &owner.id,
        RequestCloseAs::Duplicate { of },
    )
}

fn named(
    catalog: &CatalogFixture,
    actor: RequestActor<'_>,
    owner_id: &str,
    request_id: &str,
) -> Result<NamedRequest, ApiError> {
    let request = catalog
        .requests
        .get(request_id)
        .ok_or_else(|| ApiError::internal_message("a seeded request to name is missing"))?;
    Ok(NamedRequest::seen_by_actor(request, actor, owner_id)?)
}

fn resolving(
    catalog: &mut CatalogFixture,
    actor: RequestActor<'_>,
    owner_id: &str,
    resolving_id: &str,
    resolved: &Request,
) -> Result<(), ApiError> {
    let resolving = catalog
        .requests
        .get(resolving_id)
        .ok_or_else(|| ApiError::internal_message("a seeded resolving request is missing"))?;
    let mutation = edit_request_links(
        resolving,
        actor,
        &[],
        EditRequestLinksInput {
            actor_user_id: owner_id.to_string(),
            resolve: vec![NamedRequest::seen_by_actor(resolved, actor, owner_id)?],
            stop_resolving: Vec::new(),
            now_unix: resolving.created_at_unix,
        },
    )?;
    catalog.request_links.extend(mutation.added);
    Ok(())
}

fn closed(
    catalog: &mut CatalogFixture,
    request: Request,
    owner_id: &str,
    reason: RequestCloseAs,
) -> Result<(), ApiError> {
    let CloseRequestMutation::Closed { request, event } = close_request(
        request.clone(),
        Vec::new(),
        Vec::new(),
        CloseRequestInput {
            request_id: request.id.clone(),
            actor_user_id: owner_id.to_string(),
            actor_is_maintainer: true,
            reason: Some(reason),
            event_id: format!("event_{}_closed", request.id),
            now_unix: request.created_at_unix + 1,
        },
    )?
    else {
        return Err(ApiError::internal_message(
            "a seeded request with an ask was deleted instead of closed",
        ));
    };
    saved(catalog, request, [event]);
    Ok(())
}

fn discussed(
    catalog: &mut CatalogFixture,
    request: Request,
    actor: RequestActor<'_>,
    owner_id: &str,
) -> Result<(), ApiError> {
    let opened = create_request_discussion(
        request,
        actor,
        false,
        CreateRequestDiscussionInput {
            request_id: "req_demo_asked".to_string(),
            id: "discussion_demo_asked_timeout".to_string(),
            actor_user_id: owner_id.to_string(),
            client_discussion_id: "seed_asked_timeout".to_string(),
            body_markdown: "Does this also happen on the token refresh, or only on first sign-in?"
                .to_string(),
            anchor: None,
            now_unix: 1_790_000_601,
        },
    )?;
    let replied = create_request_discussion_reply(
        opened.request,
        actor,
        opened.discussion,
        None,
        false,
        CreateRequestDiscussionReplyInput {
            request_id: "req_demo_asked".to_string(),
            discussion_id: "discussion_demo_asked_timeout".to_string(),
            id: "discussion_reply_demo_asked_timeout".to_string(),
            actor_user_id: owner_id.to_string(),
            client_reply_id: "seed_asked_timeout_reply".to_string(),
            body_markdown: "Reproduced on first sign-in with the network throttled.".to_string(),
            reply_to_reply_id: None,
            now_unix: 1_790_000_602,
        },
    )?;
    catalog
        .request_discussions
        .insert(replied.discussion.id.clone(), replied.discussion);
    catalog
        .request_discussion_replies
        .insert(replied.reply.id.clone(), replied.reply);
    saved(catalog, replied.request, replied.activity_event);
    Ok(())
}

fn backlog(catalog: &mut CatalogFixture, repo_id: &str) -> Result<(), ApiError> {
    let titles = BACKLOG_PLACES.iter().flat_map(|place| {
        BACKLOG_PROBLEMS
            .iter()
            .map(move |problem| format!("{problem} {place}"))
    });
    for (index, title) in (0_u64..).zip(titles) {
        let text_markdown = format!("{title}. Seen on version 2.14.{}.", index % 4);
        if index % 4 == 3 {
            asked_natively(
                catalog,
                repo_id,
                SeedNativeAsk {
                    id: &format!("req_demo_backlog_{index}"),
                    asker_user_id: super::request_discussions::CONTRIBUTOR_ID,
                    asker_role: RequestActorRole::Public,
                    view: ViewId::public(),
                    title: &title,
                    text_markdown: &text_markdown,
                    now_unix: 1_770_000_000 + index * 250_000,
                },
            )?;
            continue;
        }
        opened(
            catalog,
            repo_id,
            SeedAsk {
                id: &format!("req_demo_backlog_{index}"),
                asker: [TOMASZ, INES, MAREK][index as usize % 3],
                github_issue_number: 200 + index,
                title: &title,
                text_markdown: &text_markdown,
                asked_at_unix: 1_770_000_000 + index * 250_000,
                comments: &[],
                now_unix: 1_790_000_640 + index,
            },
        )?;
    }
    Ok(())
}

fn next_ask_number(catalog: &CatalogFixture, repo_id: &str) -> u64 {
    catalog
        .requests
        .values()
        .filter(|request| request.repo_id == repo_id)
        .filter_map(|request| request.ask.as_ref())
        .map(|ask| ask.number)
        .max()
        .unwrap_or(0)
        + 1
}

fn asked_natively(
    catalog: &mut CatalogFixture,
    repo_id: &str,
    ask: SeedNativeAsk<'_>,
) -> Result<Request, ApiError> {
    let asker_view = match ask.asker_role {
        RequestActorRole::Public => ViewId::public(),
        RequestActorRole::Member | RequestActorRole::Owner => ViewId::private(),
    };
    let opened = open_native_ask_request(
        OpenNativeAskFacts::default(),
        OpenNativeAskInput {
            id: ask.id.to_string(),
            repo_id: repo_id.to_string(),
            number: next_ask_number(catalog, repo_id),
            asker_user_id: ask.asker_user_id.to_string(),
            asker_role: ask.asker_role,
            asker_view,
            title: ask.title.to_string(),
            text_markdown: ask.text_markdown.to_string(),
            view: ask.view,
            event_id: format!("event_{}_started", ask.id),
            now_unix: ask.now_unix,
        },
        &Views::builtin(),
    )?;
    saved(catalog, opened.request.clone(), [opened.event]);
    Ok(opened.request)
}

fn opened(
    catalog: &mut CatalogFixture,
    repo_id: &str,
    ask: SeedAsk<'_>,
) -> Result<Request, ApiError> {
    let source_url = format!(
        "https://github.com/{repo_id}/issues/{}",
        ask.github_issue_number
    );
    let result = import_github_issue(
        OpenRequestFromAskFacts::default(),
        GitHubIssue {
            number: ask.github_issue_number,
            title: ask.title.to_string(),
            body: ask.text_markdown.to_string(),
            author: account(ask.asker)?,
            source_url: source_url.clone(),
            created_at_unix: Some(ask.asked_at_unix),
        },
        GitHubIssueComments::Read {
            comments: ask
                .comments
                .iter()
                .map(|comment| {
                    Ok(GitHubIssueComment {
                        id: comment.id,
                        author: account(comment.author)?,
                        body: comment.body.to_string(),
                        source_url: format!("{source_url}#issuecomment-{}", comment.id),
                        created_at_unix: Some(comment.created_at_unix),
                    })
                })
                .collect::<Result<_, ApiError>>()?,
            later_comments_unread: false,
        },
        ImportGitHubIssueInput {
            request_id: ask.id.to_string(),
            repo_id: repo_id.to_string(),
            view: ViewId::public(),
            ask_number: next_ask_number(catalog, repo_id),
            started_event_id: format!("event_{}_started", ask.id),
            discussion_ids: ask
                .comments
                .iter()
                .map(|comment| format!("discussion_{}_{}", ask.id, comment.id))
                .collect(),
            now_unix: ask.now_unix,
        },
        &Views::builtin(),
    )?;
    let GitHubIssueImportResult::Imported(imported) = result else {
        return Err(ApiError::internal_message(format!(
            "seeded issue {} was not imported: {result:?}",
            ask.github_issue_number
        )));
    };
    catalog.request_discussions.extend(
        imported
            .discussions
            .into_iter()
            .map(|discussion| (discussion.id.clone(), discussion)),
    );
    saved(catalog, imported.request.clone(), [imported.started]);
    Ok(imported.request)
}

fn account((id, login): (u64, &str)) -> Result<GitHubAccount, ApiError> {
    Ok(GitHubAccount::new(
        id,
        login,
        GitHubAccountType::User,
        None,
    )?)
}

fn saved(
    catalog: &mut CatalogFixture,
    request: Request,
    events: impl IntoIterator<Item = RequestEvent>,
) {
    catalog.requests.insert(request.id.clone(), request);
    catalog
        .request_events
        .extend(events.into_iter().map(|event| (event.id.clone(), event)));
}
