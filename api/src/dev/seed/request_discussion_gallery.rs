use super::{CONTRIBUTOR_ID, MAINTAINER_ID};
use crate::error::ApiError;
use crate::use_cases::request_discussion_mutation::{
    CreateRequestDiscussionReplyCommand, DiscussionTransition, TransitionRequestDiscussionCommand,
    persist_discussion, persist_discussion_transition, persist_reply,
};
use scope_domain::requests::{CreateRequestDiscussionInput, RequestDiscussionAnchor};
use scope_postgres::db::MetadataStore;

const REQUEST_ID: &str = "req_demo_ready";
const RETRY_CAP_MAINTAINER_REPLY_ID: &str = "discussion_reply_demo_retry_cap_maintainer";
const RETRY_CAP_CONTRIBUTOR_REPLY_ID: &str = "discussion_reply_demo_retry_cap_quote";
const RESOLVED_DOCS_ID: &str = "discussion_demo_resolved_docs";

pub(super) async fn relay(
    metadata: &MetadataStore,
    owner_id: &str,
    now: u64,
) -> Result<(), ApiError> {
    let requests = metadata.requests();
    for (request, topic, author, body, minutes) in [
        (
            "req_relay_retention",
            "retention",
            MAINTAINER_ID,
            "The clock starts after the last failed attempt. Which window should I use before deleting the order data?",
            23,
        ),
        (
            "req_relay_order_retries",
            "order_retries",
            owner_id,
            "If the store saved the order, losing its reply shouldn’t create a second one.",
            6,
        ),
    ] {
        persist_discussion(
            &requests,
            CreateRequestDiscussionInput {
                request_id: request.into(),
                id: format!("discussion_relay_{topic}"),
                actor_user_id: author.into(),
                client_discussion_id: format!("seed_relay_{topic}"),
                body_markdown: body.into(),
                anchor: None,
                now_unix: now - minutes * 60,
            },
        )
        .await?;
    }
    let reply = CreateRequestDiscussionReplyCommand {
        request_id: "req_relay_order_retries".into(),
        discussion_id: "discussion_relay_order_retries".into(),
        id: "discussion_reply_relay_order_retries".into(),
        actor_user_id: CONTRIBUTOR_ID.into(),
        client_reply_id: "seed_relay_order_retries_reply".into(),
        body_markdown: "I tested this by dropping the first two replies. The sample store checks the delivery ID before saving anything.".into(),
        reply_to_reply_id: None,
        wait_after_reply: false,
        now_unix: now - 4 * 60,
    };
    persist_reply(&requests, reply, None).await?;
    Ok(())
}

type SeedReply = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
);
type SeedConversation = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static [SeedReply],
);

const CONVERSATIONS: [SeedConversation; 3] = [
    (
        "discussion_demo_retry_cap",
        CONTRIBUTOR_ID,
        "seed_retry_cap",
        concat!(
            "Should the retry cap remain **2 seconds**, or should callers be able to ",
            "override it? I like the predictable default, but an explicit constant might ",
            "make the policy easier to discover."
        ),
        &[
            (
                RETRY_CAP_MAINTAINER_REPLY_ID,
                MAINTAINER_ID,
                "seed_retry_cap_maintainer",
                concat!(
                    "Two seconds gives a busy server time to recover. Let's extract ",
                    "`MAX_RETRY_DELAY_MS` and leave per-call overrides out of this request."
                ),
                None,
            ),
            (
                RETRY_CAP_CONTRIBUTOR_REPLY_ID,
                CONTRIBUTOR_ID,
                "seed_retry_cap_quote",
                concat!(
                    "Agreed. Quoting the maintainer response here so the decision remains ",
                    "attached to the suggestion: keep the fixed cap and name the constant."
                ),
                Some(RETRY_CAP_MAINTAINER_REPLY_ID),
            ),
            (
                "discussion_reply_demo_retry_cap_nested",
                MAINTAINER_ID,
                "seed_retry_cap_nested",
                concat!(
                    "Exactly. Keeping that decision nested here makes the implementation history ",
                    "easy to follow without expanding the whole conversation."
                ),
                Some(RETRY_CAP_CONTRIBUTOR_REPLY_ID),
            ),
        ],
    ),
    (
        "discussion_demo_jitter",
        MAINTAINER_ID,
        "seed_jitter",
        concat!(
            "Can we add a small amount of jitter before this lands? Simultaneous clients ",
            "currently retry on exactly the same boundaries."
        ),
        &[(
            "discussion_reply_demo_jitter",
            CONTRIBUTOR_ID,
            "seed_jitter_reply",
            concat!(
                "Yes. I'll use bounded positive jitter and add a deterministic unit test ",
                "around the range rather than snapshotting random values."
            ),
            None,
        )],
    ),
    (
        RESOLVED_DOCS_ID,
        CONTRIBUTOR_ID,
        "seed_resolved_docs",
        concat!(
            "The helper returns milliseconds, but the name `retryDelay` does not state ",
            "the unit. Could the doc comment make that explicit?"
        ),
        &[(
            "discussion_reply_demo_resolved_docs",
            MAINTAINER_ID,
            "seed_resolved_docs_reply",
            "The new doc comment now says the returned delay is in milliseconds.",
            None,
        )],
    ),
];

const REVISION_DISCUSSIONS: [(&str, &str, &str, &str, &str); 3] = [
    (
        "discussion_demo_revision_jitter",
        "event_req_demo_ready_revision_2",
        MAINTAINER_ID,
        "seed_revision_jitter",
        concat!(
            "The bounded jitter looks right. A deterministic random source in the tests ",
            "would make the boundary behavior easy to review."
        ),
    ),
    (
        "discussion_demo_revision_tests",
        "event_req_demo_ready_revision_3",
        CONTRIBUTOR_ID,
        "seed_revision_tests",
        "The tests now pin both the zero-jitter and maximum-jitter edges.",
    ),
    (
        "discussion_demo_revision_final",
        "event_req_demo_ready_revision_4",
        MAINTAINER_ID,
        "seed_revision_final",
        concat!(
            "This closes the loop nicely: exported policy, implementation, tests, and ",
            "contributor documentation all agree."
        ),
    ),
];

pub(super) async fn seed_request_discussion_gallery(
    metadata: &MetadataStore,
    started_at: u64,
) -> Result<(), ApiError> {
    let requests = metadata.requests();
    let discussion = |id: &str, actor: &str, client: &str, body: &str, anchor, now_unix| {
        CreateRequestDiscussionInput {
            request_id: REQUEST_ID.to_string(),
            id: id.to_string(),
            actor_user_id: actor.to_string(),
            client_discussion_id: client.to_string(),
            body_markdown: body.to_string(),
            anchor,
            now_unix,
        }
    };
    for ((id, actor, client, body, replies), at) in CONVERSATIONS.into_iter().zip(0_u64..) {
        let now_unix = started_at + at * 10;
        persist_discussion(
            &requests,
            discussion(id, actor, client, body, None, now_unix),
        )
        .await?;
        for (&(reply_id, actor, client, body, reply_to), offset) in replies.iter().zip(1_u64..) {
            let reply = CreateRequestDiscussionReplyCommand {
                request_id: REQUEST_ID.to_string(),
                discussion_id: id.to_string(),
                id: reply_id.to_string(),
                actor_user_id: actor.to_string(),
                client_reply_id: client.to_string(),
                body_markdown: body.to_string(),
                reply_to_reply_id: reply_to.map(str::to_string),
                wait_after_reply: false,
                now_unix: now_unix + offset,
            };
            persist_reply(&requests, reply, None).await?;
        }
    }
    let resolve = TransitionRequestDiscussionCommand {
        request_id: REQUEST_ID.to_string(),
        discussion_id: RESOLVED_DOCS_ID.to_string(),
        actor_user_id: MAINTAINER_ID.to_string(),
        event_id: "event_demo_discussion_resolved".to_string(),
        now_unix: started_at + 22,
        transition: DiscussionTransition::Resolve,
    };
    persist_discussion_transition(&requests, resolve).await?;
    for ((id, revision_id, actor, client, body), index) in REVISION_DISCUSSIONS.into_iter().zip(0..)
    {
        let anchor = Some(RequestDiscussionAnchor {
            revision_id: revision_id.to_string(),
            commit_oid: None,
            path: None,
            lines: None,
        });
        let now_unix = started_at + 30 + index;
        persist_discussion(
            &requests,
            discussion(id, actor, client, body, anchor, now_unix),
        )
        .await?;
    }
    Ok(())
}
