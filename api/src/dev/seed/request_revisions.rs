use crate::{
    error::ApiError,
    vcs::seed::{SeedBase, SeedRevision},
};
use scope_domain::requests::{
    RecordRequestRevisionInput, Request, RequestActor, RequestRevisionGitFacts,
    record_request_revision,
};
use scope_postgres::db::CatalogFixture;

const RETRY_NAMED_CAP: &str = concat!(
    "const MAX_RETRY_DELAY_MS = 2_000\n\n",
    "/** Returns the retry delay in milliseconds. */\n",
    "export function retryDelay(attempt: number) {\n",
    "  return Math.min(attempt * 250, MAX_RETRY_DELAY_MS)\n",
    "}\n",
);
const RETRY_WITH_JITTER: &str = concat!(
    "const MAX_RETRY_DELAY_MS = 2_000\n",
    "const MAX_JITTER_MS = 125\n\n",
    "/** Returns the retry delay in milliseconds with bounded positive jitter. */\n",
    "export function retryDelay(attempt: number, random = Math.random) {\n",
    "  const base = Math.min(attempt * 250, MAX_RETRY_DELAY_MS)\n",
    "  return base + Math.floor(random() * MAX_JITTER_MS)\n",
    "}\n",
);
const RETRY_TESTS: &str = concat!(
    "import { strict as assert } from 'node:assert'\n",
    "import { retryDelay } from '../src/retry'\n\n",
    "assert.equal(retryDelay(20, () => 0), 2_000)\n",
    "assert.equal(retryDelay(20, () => 0.999), 2_124)\n",
);
const RETRY_GUIDE: &str = concat!(
    "# Retry behavior\n\n",
    "Remote operations use bounded linear backoff with a two-second cap. ",
    "A small positive jitter keeps simultaneous clients from retrying together.\n",
);
const RETRY_FINAL: &str = concat!(
    "export const RETRY_POLICY = { maxDelayMs: 2_000, maxJitterMs: 125 } as const\n\n",
    "/** Returns the retry delay in milliseconds with bounded positive jitter. */\n",
    "export function retryDelay(attempt: number, random = Math.random) {\n",
    "  const base = Math.min(attempt * 250, RETRY_POLICY.maxDelayMs)\n",
    "  return base + Math.floor(random() * RETRY_POLICY.maxJitterMs)\n",
    "}\n",
);

pub(super) struct RevisionSpec {
    pub(super) files: &'static [(&'static str, &'static str)],
    pub(super) note: &'static str,
}

pub(super) const BOUNDED_RETRY_REVISIONS: &[RevisionSpec] = &[
    RevisionSpec {
        files: &[("/src/retry.ts", RETRY_NAMED_CAP)],
        note: "Extract the retry cap and document milliseconds.",
    },
    RevisionSpec {
        files: &[("/src/retry.ts", RETRY_WITH_JITTER)],
        note: "Add bounded positive jitter after maintainer feedback.",
    },
    RevisionSpec {
        files: &[("/tests/retry.test.ts", RETRY_TESTS)],
        note: "Cover the retry cap and jitter range with deterministic tests.",
    },
    RevisionSpec {
        files: &[
            ("/src/retry.ts", RETRY_FINAL),
            ("/docs/retries.md", RETRY_GUIDE),
        ],
        note: "Publish the retry policy and add the contributor guide.",
    },
];

pub(super) struct Revised<'a> {
    pub(super) event_id: String,
    pub(super) note: &'a str,
    pub(super) now_unix: u64,
}

pub(super) fn record(
    catalog: &mut CatalogFixture,
    actor: RequestActor<'_>,
    (request, actor_user_id): (Request, &str),
    (base, native): (&SeedBase, SeedRevision),
    revised: Revised<'_>,
) -> Result<Request, ApiError> {
    let expected_old_head_oid = Some(request.change()?.head_oid.clone());
    let request_id = request.id.clone();
    let event_id_exists = catalog.request_events.contains_key(&revised.event_id);
    let mutation = record_request_revision(
        request,
        actor,
        event_id_exists,
        RecordRequestRevisionInput {
            new_base: None,
            new_base_stack_depth: None,
            request_id,
            actor_user_id: actor_user_id.to_string(),
            expected_old_head_oid,
            new_head_oid: native.head_oid,
            git_facts: RequestRevisionGitFacts {
                contains_old_head: true,
                contained_main_oid: Some(base.main_oid.clone()),
                contained_main_descends_from_base: true,
            },
            event_id: revised.event_id,
            body: Some(revised.note.to_string()),
            now_unix: revised.now_unix,
        },
    )?;
    let revision_id = mutation.revision.id.clone();
    catalog
        .request_events
        .insert(mutation.event.id.clone(), mutation.event);
    catalog
        .native_request_uploads
        .insert(revision_id.clone(), native.upload);
    catalog
        .request_revisions
        .insert(revision_id, mutation.revision);
    Ok(mutation.request)
}
