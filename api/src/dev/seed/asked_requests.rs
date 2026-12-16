use super::request_revisions::{Revised, record};
use crate::{
    error::ApiError,
    vcs::seed::{SeedBase, SeedRevision},
};
use scope_domain::{
    account::UserAccount,
    github::account::{GitHubAccount, GitHubAccountType},
    repository::access::RepositoryAccess,
    requests::{
        AttachRequestChangeFacts, AttachRequestChangeInput, CloseRequestInput,
        CloseRequestMutation, CreateRequestDiscussionInput, CreateRequestDiscussionReplyInput,
        EditRequestIdentityInput, EditRequestLinksInput, GitHubIssue, GitHubIssueComment,
        GitHubIssueImportResult, ImportGitHubIssueInput, NamedRequest, OpenNativeAskFacts,
        OpenNativeAskInput, OpenRequestFromAskFacts, Request, RequestActor, RequestActorRole,
        RequestCloseAs, RequestEvent, RequestWorkInput, attach_request_change, close_request,
        create_request_discussion, create_request_discussion_reply, edit_request_identity,
        edit_request_links, import_github_issue, open_native_ask_request, start_request_work,
    },
    views::{ViewId, Views},
};
use scope_postgres::db::CatalogFixture;

pub(super) struct SeedAskedRequests {
    pub(super) public_main: SeedBase,
    pub(super) draft: SeedRevision,
}

type Asker = (u64, &'static str);
type SeedAsk<'a> = (&'a str, Asker, u64, &'a str, &'a str, u64, u64);
type SeedNativeAsk<'a> = (&'a str, &'a str, RequestActorRole, &'a str, &'a str, u64);
type SeedComment = (u64, Asker, &'static str, u64);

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
    (
        2_901_114_207,
        INES,
        concat!(
            "Same here on hotel wifi. The request in the network tab is still pending when ",
            "the error shows, so the page gives up before the server does."
        ),
        1_782_086_400,
    ),
    (
        2_903_550_981,
        TOMASZ,
        concat!(
            "Confirmed on 2.14.2 as well. Setting `session.timeout_ms` to 60000 in the ",
            "config works around it for now."
        ),
        1_782_345_600,
    ),
];
const CSV_HEADER_TEXT: &str = concat!(
    "Exporting the retry log to CSV writes the rows but not the header row, so the ",
    "columns have no names when the file opens in a spreadsheet.\n\n",
    "1. Open the retry log.\n",
    "2. Choose Export, then CSV.\n\n",
    "The first line of the file should name the columns."
);

const LATER_ASKS: [SeedAsk<'static>; 5] = [
    (
        "req_demo_asked_taken",
        TOMASZ,
        97,
        "Rework sign-in for slow and offline networks",
        "Sign-in should queue while the network is down and finish when it returns.",
        1_777_000_000,
        1_790_000_610,
    ),
    (
        "req_demo_asked_draft",
        INES,
        151,
        "Export to CSV drops the header row",
        CSV_HEADER_TEXT,
        1_785_000_000,
        1_790_000_620,
    ),
    (
        "req_demo_asked_closed",
        INES,
        104,
        "Billing page ignores the system theme",
        "The billing page stays light when the system theme is dark.",
        1_779_000_000,
        1_790_000_630,
    ),
    (
        "req_demo_asked_fixed",
        MAREK,
        88,
        "The docs do not say how to cut a release",
        "I could not find the release steps anywhere in the docs.",
        1_776_000_000,
        1_790_000_700,
    ),
    (
        "req_demo_asked_duplicate",
        INES,
        105,
        "Billing settings stay light in dark mode",
        "The billing settings ignore the dark theme.",
        1_780_000_000,
        1_790_000_710,
    ),
];

pub(super) fn seed(
    catalog: &mut CatalogFixture,
    owner: &UserAccount,
    repo_id: &str,
    facts: SeedAskedRequests,
) -> Result<(), ApiError> {
    for seeded in [TOMASZ, INES, MAREK] {
        catalog.github_accounts.push(account(seeded)?);
    }
    let views = Views::builtin();
    let access = RepositoryAccess::full_view_reader(&views);
    let actor = RequestActor {
        access: &access,
        is_invitee: false,
        views: &views,
    };
    let title = "Login times out after 30 seconds on slow connections";
    let login = (
        "req_demo_asked",
        TOMASZ,
        142,
        title,
        LOGIN_TIMEOUT_TEXT,
        1_782_000_000,
        1_790_000_600,
    );
    let asked = opened(catalog, repo_id, login, LOGIN_TIMEOUT_COMMENTS)?;
    discussed(catalog, asked.clone(), actor, &owner.id)?;
    backlog(catalog, repo_id)?;
    let private = (
        "req_demo_asked_native_private",
        owner.id.as_str(),
        RequestActorRole::Owner,
        "Rotate the staging signing key before the next release",
        "The staging signing key is older than our rotation policy allows.",
        1_790_000_605,
    );
    asked_natively(catalog, repo_id, private, super::full_view())?;
    for ask in LATER_ASKS {
        opened(catalog, repo_id, ask, &[])?;
    }
    let taken = start_request_work(
        seeded(catalog, "req_demo_asked_taken")?.clone(),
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
    let attached = attach_request_change(
        seeded(catalog, "req_demo_asked_draft")?.clone(),
        actor,
        AttachRequestChangeFacts::default(),
        AttachRequestChangeInput {
            request_id: "req_demo_asked_draft".to_string(),
            actor_user_id: owner.id.clone(),
            name: "csv-header-row".to_string(),
            main_oid: facts.public_main.main_oid.clone(),
            event_id: "event_req_demo_asked_draft_change_attached".to_string(),
            now_unix: 1_790_000_621,
        },
    )?;
    catalog
        .request_events
        .insert(attached.event.id.clone(), attached.event);
    let uploaded = Revised {
        event_id: "event_req_demo_asked_draft_uploaded".to_string(),
        note: "Write the CSV header row",
        now_unix: 1_790_000_622,
    };
    let author = (attached.request, owner.id.as_str());
    let draft = (&facts.public_main, facts.draft);
    let uploaded = record(catalog, actor, author, draft, uploaded)?;
    let described = edit_request_identity(
        uploaded,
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
    saved(catalog, described.request, [described.event]);
    let not_planned = RequestCloseAs::NotPlanned;
    closed(catalog, "req_demo_asked_closed", &owner.id, not_planned)?;
    for resolving_id in ["req_demo_ready", "req_demo_working", "req_demo_accepted"] {
        resolving(catalog, actor, &owner.id, resolving_id, &asked)?;
    }
    let fixed_by = Some(named(catalog, actor, &owner.id, "req_demo_accepted")?);
    let completed = RequestCloseAs::Completed { fixed_by };
    closed(catalog, "req_demo_asked_fixed", &owner.id, completed)?;
    let of = named(catalog, actor, &owner.id, "req_demo_backlog_1")?;
    let duplicate = RequestCloseAs::Duplicate { of };
    closed(catalog, "req_demo_asked_duplicate", &owner.id, duplicate)
}

fn seeded<'a>(catalog: &'a CatalogFixture, request_id: &str) -> Result<&'a Request, ApiError> {
    catalog
        .requests
        .get(request_id)
        .ok_or_else(|| ApiError::internal_message("a seeded request is missing"))
}

fn named(
    catalog: &CatalogFixture,
    actor: RequestActor<'_>,
    owner_id: &str,
    request_id: &str,
) -> Result<NamedRequest, ApiError> {
    let request = seeded(catalog, request_id)?;
    Ok(NamedRequest::seen_by_actor(request, actor, owner_id)?)
}

fn resolving(
    catalog: &mut CatalogFixture,
    actor: RequestActor<'_>,
    owner_id: &str,
    resolving_id: &str,
    resolved: &Request,
) -> Result<(), ApiError> {
    let resolving = seeded(catalog, resolving_id)?;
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
    request_id: &str,
    owner_id: &str,
    reason: RequestCloseAs,
) -> Result<(), ApiError> {
    let request = seeded(catalog, request_id)?;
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
        let id = format!("req_demo_backlog_{index}");
        let asked_at_unix = 1_770_000_000 + index * 250_000;
        if index % 4 == 3 {
            let asker = super::CONTRIBUTOR_ID;
            let role = RequestActorRole::Public;
            let ask = (&*id, asker, role, &*title, &*text_markdown, asked_at_unix);
            asked_natively(catalog, repo_id, ask, super::open_view()?)?;
            continue;
        }
        let asker = [TOMASZ, INES, MAREK][index as usize % 3];
        let now_unix = 1_790_000_640 + index;
        let number = 200 + index;
        let ask = (
            &*id,
            asker,
            number,
            &*title,
            &*text_markdown,
            asked_at_unix,
            now_unix,
        );
        opened(catalog, repo_id, ask, &[])?;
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
    (id, asker_user_id, asker_role, title, text_markdown, now_unix): SeedNativeAsk<'_>,
    view: ViewId,
) -> Result<(), ApiError> {
    let asker_view = match asker_role {
        RequestActorRole::Public => super::open_view()?,
        RequestActorRole::Member | RequestActorRole::Owner => super::full_view(),
    };
    let opened = open_native_ask_request(
        OpenNativeAskFacts::default(),
        OpenNativeAskInput {
            id: id.to_string(),
            repo_id: repo_id.to_string(),
            number: next_ask_number(catalog, repo_id),
            asker_user_id: asker_user_id.to_string(),
            asker_role,
            asker_view,
            title: title.to_string(),
            text_markdown: text_markdown.to_string(),
            view,
            event_id: format!("event_{id}_started"),
            now_unix,
        },
        &Views::builtin(),
    )?;
    saved(catalog, opened.request, [opened.event]);
    Ok(())
}

fn opened(
    catalog: &mut CatalogFixture,
    repo_id: &str,
    (id, asker, number, title, text_markdown, asked_at_unix, now_unix): SeedAsk<'_>,
    comments: &[SeedComment],
) -> Result<Request, ApiError> {
    let source_url = format!("https://github.com/{repo_id}/issues/{number}");
    let result = import_github_issue(
        OpenRequestFromAskFacts::default(),
        GitHubIssue {
            number,
            title: title.to_string(),
            body: text_markdown.to_string(),
            author: account(asker)?,
            source_url: source_url.clone(),
            created_at_unix: Some(asked_at_unix),
        },
        comments
            .iter()
            .map(|&(comment_id, author, body, created_at_unix)| {
                Ok(GitHubIssueComment {
                    id: comment_id,
                    author: account(author)?,
                    body: body.to_string(),
                    source_url: format!("{source_url}#issuecomment-{comment_id}"),
                    created_at_unix: Some(created_at_unix),
                })
            })
            .collect::<Result<_, ApiError>>()?,
        ImportGitHubIssueInput {
            request_id: id.to_string(),
            repo_id: repo_id.to_string(),
            view: super::open_view()?,
            ask_number: next_ask_number(catalog, repo_id),
            started_event_id: format!("event_{id}_started"),
            discussion_ids: comments
                .iter()
                .map(|comment| format!("discussion_{id}_{}", comment.0))
                .collect(),
            now_unix,
        },
        &Views::builtin(),
    )?;
    let GitHubIssueImportResult::Imported(imported) = result else {
        return Err(ApiError::internal_message(format!(
            "seeded issue {number} was not imported: {result:?}"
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

fn account((id, login): Asker) -> Result<GitHubAccount, ApiError> {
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

pub(super) fn relay(
    catalog: &mut CatalogFixture,
    owner: &UserAccount,
    repo_id: &str,
    now: u64,
) -> Result<(), ApiError> {
    let asks = [
        (
            "req_demo_asked",
            "Space out retries when a receiver is overloaded",
            "After a 503 our workers all wake up together. Could we cap the delay and add some jitter? I can reproduce this by restarting the invoice receiver with a backlog.",
        ),
        (
            "req_relay_timeout",
            "Cancel a delivery with an AbortSignal",
            "When the order worker shuts down, an in-flight POST keeps it alive. Please let me pass the worker's signal through to fetch.",
        ),
        (
            "req_relay_batch",
            "Support sending a batch in one HTTP request",
            "Our analytics sink accepts arrays. Is there a way to batch events while keeping a distinct deduplication key for each one?",
        ),
        (
            "req_relay_after",
            "Respect Retry-After on a 429",
            "Our provider sends a retry delay in seconds during maintenance. Please handle both seconds and HTTP dates, including dates that have already passed.",
        ),
        (
            "req_relay_order",
            "Preserve order when two events for the same invoice arrive during a retry",
            "We saw invoice.paid before invoice.created. Can the receiver detect an event that arrived out of order?",
        ),
        (
            "req_relay_empty",
            "Accept a 204 with an empty response body",
            "Some examples call response.json() after a successful delivery. Our receiver returns no content.",
        ),
    ];
    let days = (1..=asks.len() as u64).rev();
    for ((id, title, text), days) in asks.into_iter().zip(days) {
        let ask = (
            id,
            super::CONTRIBUTOR_ID,
            RequestActorRole::Public,
            title,
            text,
            now - days * 86_400,
        );
        asked_natively(catalog, repo_id, ask, super::open_view()?)?;
    }
    let private = (
        "req_demo_asked_native_private",
        super::MAINTAINER_ID,
        RequestActorRole::Member,
        "Compare invoice replay totals before cutover",
        "Reconcile the staging replay log against the settlement worker and record any missing invoice IDs.",
        now - 7200,
    );
    asked_natively(catalog, repo_id, private, super::full_view())?;
    let retention = (
        "req_relay_retention",
        super::MAINTAINER_ID,
        RequestActorRole::Member,
        "How long should we keep failed deliveries?",
        concat!(
            "I’ve added a way to replay missed orders. I need one decision before I finish. How far back should a store be able to go?\n\n",
            "Reply options:\n\n",
            "- **24 hours** — Enough for a short outage. Orders expire overnight.\n",
            "- **7 days** — Gives a store time to catch up after a weekend.\n",
            "- **30 days** — Covers monthly reviews, but keeps customer data longer.",
        ),
        now - 24 * 60,
    );
    asked_natively(catalog, repo_id, retention, super::open_view()?)?;
    let views = Views::builtin();
    let access = RepositoryAccess::full_view_reader(&views);
    let actor = RequestActor {
        access: &access,
        is_invitee: false,
        views: &views,
    };
    let asked = seeded(catalog, "req_demo_asked")?.clone();
    resolving(catalog, actor, &owner.id, "req_demo_ready", &asked)
}
