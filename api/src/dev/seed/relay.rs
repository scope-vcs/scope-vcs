use super::{
    BOUNDED_RETRY_REVISIONS, CONTRIBUTOR_ID, MAINTAINER_ID, SeedRequest, SeedRequestOutcome,
    UPDATE_DEMO_RETRY_HELPER, add_maintainer, asked_requests, full_view, native, open_view,
    relay_media, relay_presentations, repo, request_discussion_gallery, save_requests,
    seed_request,
};
use crate::{
    error::ApiError,
    persistence::unix_now,
    state::AppState,
    vcs::seed::{SeedCommit, SeedFiles},
};
use scope_domain::{account::UserAccount, requests::RequestAttentionAction};
use scope_postgres::db::{ApplyRequestAttentionCommand, CatalogFixture};

const CLIENT: &SeedFiles<'_> = &[
    (
        "/.github/workflows/relay.yml",
        r#"name: Relay
on:
  push:
    branches: [main, 'scope/**']
permissions:
  contents: read
jobs:
  test:
    name: Delivery tests
    runs-on: ubuntu-24.04
    timeout-minutes: 5
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
        with:
          persist-credentials: false
      - uses: actions/setup-node@249970729cb0ef3589644e2896645e5dc5ba9c38 # v6.5.0
        with:
          node-version: '24'
          package-manager-cache: false
      - run: node --test tests/*.test.ts
"#,
    ),
    (
        "/package.json",
        r#"{
  "name": "@relay/webhooks",
  "version": "0.8.0",
  "type": "module",
  "exports": "./src/index.ts",
  "files": ["src"],
  "scripts": { "test": "tsx --test tests/*.test.ts" },
  "devDependencies": { "tsx": "^4.20.0" }
}
"#,
    ),
    (
        "/src/index.ts",
        r#"export { send } from './send.ts'
export type { Webhook } from './event.ts'
"#,
    ),
    (
        "/src/event.ts",
        r#"export interface Webhook<T = unknown> {
  id: string
  type: string
  data: T
}
"#,
    ),
    (
        "/src/send.ts",
        r#"import type { Webhook } from './event.ts'

export async function send(url: string, event: Webhook, post = fetch) {
  return post(url, {
    method: 'POST',
    redirect: 'error',
    headers: {
      'content-type': 'application/json',
      'idempotency-key': event.id,
      'webhook-event': event.type,
    },
    body: JSON.stringify(event),
  })
}
"#,
    ),
    (
        "/tests/send.test.ts",
        r#"import { strict as assert } from 'node:assert'
import { test } from 'node:test'
import { send } from '../src/index.ts'

test('replaying an event preserves the deduplication key', async () => {
  const event = { id: 'evt_42', type: 'order.paid', data: { total: 1800 } }
  const keys: string[] = []
  const receive: typeof fetch = async (_, init) => {
    keys.push(new Headers(init?.headers).get('idempotency-key')!)
    assert.deepEqual(JSON.parse(String(init?.body)), event)
    return new Response(null, { status: 204 })
  }
  await send('https://receiver.example/orders', event, receive)
  await send('https://receiver.example/orders', event, receive)
  assert.deepEqual(keys, ['evt_42', 'evt_42'])
})
"#,
    ),
];

const GUIDE: &SeedFiles<'_> = &[
    ("/README.html", include_str!("relay.html")),
    (
        "/README.md",
        r#"# Relay

Send webhooks from TypeScript with a stable key for every event.

```ts
import { send } from './src/index.ts'

const response = await send('https://receiver.example/orders', {
  id: 'evt_42',
  type: 'order.paid',
  data: { order: 42, total: 1800 },
})
if (!response.ok) throw new Error('Delivery failed with HTTP ' + response.status)
```

Each call makes one attempt. Keep the event ID when replaying a failed delivery.
See [delivery semantics](docs/delivery.md) for receiver behavior and [release steps](docs/release.md) for packaging.

Run `npm install` and `npm test` on Node 22 or newer. The tests use an in-memory receiver.
"#,
    ),
    (
        "/docs/delivery.md",
        r#"# Delivery semantics

A receiver can store an event even when its response never reaches the sender.
Use the `idempotency-key` header as a unique key in the same transaction as the business update.
Acknowledge duplicates with a 2xx response so a replay can finish.

| Response | Sender action |
| --- | --- |
| 2xx | Mark the event delivered |
| 429 | Respect the receiver's Retry-After header |
| 5xx | Schedule a bounded retry |
| Other 4xx | Correct the request before replaying |
"#,
    ),
    (
        "/examples/orders.ts",
        r#"import { send } from '../src/index.ts'

export async function orderPaid(url: string, order: number, total: number, post = fetch) {
  for (let attempt = 1; ; attempt++) {
    const id = crypto.randomUUID()
    try {
      return await send(url, { id, type: 'order.paid', data: { order, total } }, post)
    } catch (error) {
      if (!(error instanceof TypeError) || attempt === 3) throw error
    }
  }
}
"#,
    ),
];

const ORDER_RETRIES: &SeedFiles<'_> = &[
    (
        "/examples/orders.ts",
        r#"import { send } from '../src/index.ts'

export async function orderPaid(url: string, order: number, total: number, post = fetch) {
  const id = crypto.randomUUID()
  for (let attempt = 1; ; attempt++) {
    try {
      return await send(url, { id, type: 'order.paid', data: { order, total } }, post)
    } catch (error) {
      if (!(error instanceof TypeError) || attempt === 3) throw error
    }
  }
}
"#,
    ),
    (
        "/tests/orders.test.ts",
        r#"import { strict as assert } from 'node:assert'
import { test } from 'node:test'
import { orderPaid } from '../examples/orders.ts'

test('two lost replies still leave one saved order', async () => {
  const saved = new Set<string>()
  let attempts = 0
  const store: typeof fetch = async (_, init) => {
    const id = new Headers(init?.headers).get('idempotency-key')
    assert.ok(id)
    saved.add(id)
    if (++attempts < 3) throw new TypeError('Reply lost')
    return new Response(null, { status: 204 })
  }
  await orderPaid('https://receiver.example/orders', 1042, 1800, store)
  assert.equal(attempts, 3)
  assert.equal(saved.size, 1)
})
"#,
    ),
];

const OPERATIONS: &SeedFiles<'_> = &[
    (
        "/internal/notes.md",
        "# Rollout\n\nStart with the invoice worker. Compare accepted and deduplicated deliveries for one settlement window before enabling order events.\n",
    ),
    ("/internal/limits.ts", "export const replayBatchSize = 25\n"),
    (
        "/internal/receipt.ts",
        "export type Receipt = { id: string; deliveredAt: number }\n",
    ),
    (
        "/internal/replay.ts",
        r#"import { send, type Webhook } from '../src/index.ts'
import { replayBatchSize } from './limits.ts'

export async function replay(url: string, pending: Webhook[]) {
  for (const event of pending.slice(0, replayBatchSize)) {
    const response = await send(url, event)
    if (!response.ok) break
  }
}
"#,
    ),
];

const TOOLS: &SeedFiles<'_> = &[
    (
        "/tools/backfill.ts",
        r#"import { replayBatchSize } from '../internal/limits.ts'
import type { Receipt } from '../internal/receipt.ts'

export function nextBatch(receipts: Receipt[]) {
  return receipts.slice(0, replayBatchSize).map(receipt => receipt.id)
}
"#,
    ),
    (
        "/tools/replay.ts",
        "export { replay } from '../internal/replay.ts'\n",
    ),
];

const RELEASE: &SeedFiles<'_> = &[(
    "/docs/release.md",
    r#"# Release checklist

1. Run `npm test` with a clean install.
2. Inspect `npm pack --dry-run` and confirm the package includes the client and README without the operator tools.
3. Send a test invoice twice to an isolated receiver. Confirm it stores one invoice and acknowledges both attempts.
4. Record any changes to delivery headers before tagging the release.
"#,
)];

const DELIVERY: &str = r#"import type { Webhook } from './event.ts'
import { retryDelay } from './retry.ts'
import { send } from './send.ts'

export async function deliver(url: string, event: Webhook, post = fetch) {
  for (let attempt = 1; ; attempt++) {
    const response = await send(url, event, post)
    if (response.status < 500 || attempt === 4) return response
    await response.body?.cancel()
    await new Promise(resolve => setTimeout(resolve, retryDelay(attempt)))
  }
}
"#;

const DELIVERY_TEST: &str = r#"import { strict as assert } from 'node:assert'
import { test } from 'node:test'
import { deliver } from '../src/deliver.ts'

test('stops on the first client error even after a server error', async () => {
  const statuses = [503, 400, 204]
  const event = { id: 'evt_9', type: 'ping', data: {} }
  const result = await deliver('https://receiver.example/ping', event, async () =>
    new Response(null, { status: statuses.shift() })
  )
  assert.equal(result.status, 400)
  assert.deepEqual(statuses, [204])
})
"#;

const ATTEMPTS: &str = r#"import type { Webhook } from './event.ts'
import { deliver } from './deliver.ts'

export function track(url: string, event: Webhook, record: (status: number) => void) {
  return deliver(url, event, async (input, init) => {
    const response = await fetch(input, init)
    record(response.status)
    return response
  })
}
"#;

const TRACE: &str = r#"import { track } from '../src/track.ts'

export async function traceDelivery(url: string, id: string) {
  const statuses: number[] = []
  await track(url, { id, type: 'ping', data: {} }, status => statuses.push(status))
  return statuses.join(' → ')
}
"#;

pub(super) async fn already_seeded(
    state: &AppState,
    owner: &UserAccount,
    showcase: bool,
) -> Result<bool, ApiError> {
    let users = state
        .metadata
        .auth()
        .users_by_ids([owner.id.clone()])
        .await?;
    let existing = users.get(&owner.id);
    let admin = state.metadata.admin();
    let profile = admin.dev_seed_profile().await?;
    let was_showcase = match (profile, existing) {
        (Some(saved), _) => saved,
        (None, Some(user)) => {
            let repos = state.metadata.repositories();
            let public = repos.repository(&user.handle, "public-demo").await?;
            let updates = repos.repository(&user.handle, "update-demo").await?;
            (public.is_none() && updates.is_none())
                || repos.repository(&user.handle, "relay").await?.is_some()
        }
        (None, None) if !showcase => return Ok(false),
        (None, None) => true,
    };
    if was_showcase != showcase || (showcase && existing.is_some_and(|user| user != owner)) {
        return Err(ApiError::internal_message(
            "Local seed profile changed. Use a separate database or restore SCOPE_DEV_SHOWCASE and the original dev account.",
        ));
    }
    if profile.is_none() {
        admin.record_dev_seed_profile(showcase).await?;
    }
    if !showcase || existing.is_none() {
        return Ok(false);
    }
    if state
        .metadata
        .requests()
        .request_by_id("req_relay_trace")
        .await?
        .is_none()
    {
        tracing::warn!(
            "Relay is missing or incomplete. Opening the existing data unchanged. For a complete showcase, start SCOPE_DEV_SHOWCASE=1 ./dev/scope-dev up --isolated."
        );
    } else {
        if let Err(error) = relay_media::seed(state, owner).await {
            tracing::warn!(error = %error.into_operator_diagnostic(), "Could not add Relay evidence. Will retry on the next startup.");
        }
        if let Err(error) = relay_presentations::seed(state, owner).await {
            tracing::warn!(error = %error.into_operator_diagnostic(), "Could not add Relay presentations. Will retry on the next startup.");
        }
    }
    Ok(true)
}

pub(super) async fn seed(
    state: &AppState,
    mut catalog: CatalogFixture,
    owner: &UserAccount,
) -> Result<(), ApiError> {
    let now = unix_now()?;
    let mut repo = repo(owner, "relay")?;
    repo.record.description = Some("A TypeScript client for reliable webhook delivery.".into());
    add_maintainer(&mut repo, now - 14 * 86_400);
    let repo_id = &repo.record.id;
    catalog.repositories.insert(repo_id.clone(), repo.clone());
    let requests = CatalogFixture {
        repositories: catalog.repositories.clone(),
        ..CatalogFixture::default()
    };
    state
        .metadata
        .admin()
        .insert_catalog_for_seed(catalog)
        .await?;
    let start = i64::try_from(now).map_err(ApiError::internal)? - 14 * 86_400;
    for (day, id, message, files) in [
        (
            0,
            "relay-client",
            "Send typed events with stable idempotency keys",
            CLIENT,
        ),
        (
            2,
            "relay-guide",
            "Explain replay semantics with an order example",
            GUIDE,
        ),
        (
            4,
            "relay-ops",
            "Limit invoice replays to one batch per run",
            OPERATIONS,
        ),
        (
            6,
            "relay-tools",
            "Collect replay and backfill tools for operators",
            TOOLS,
        ),
    ] {
        let commit = SeedCommit {
            id,
            message,
            occurred_at_unix: start + day * 86_400,
        };
        native::commit_main(state, &repo, commit, files).await?;
    }
    let public = open_view()?;
    let initial = native::main_base(state, &repo, &public).await?;
    let release = SeedCommit {
        id: "relay-release",
        message: "Document the release checklist",
        occurred_at_unix: start + 7 * 86_400,
    };
    native::commit_main(state, &repo, release, RELEASE).await?;
    let main = native::main_base(state, &repo, &public).await?;
    let full = full_view();
    let private = native::main_base(state, &repo, &full).await?;
    let mut roots = requests.clone();
    let open = |id, name, title| SeedRequest::new(id, name, title, &public, &main);
    for (author, request) in [
        (
            CONTRIBUTOR_ID,
            SeedRequest {
                files: ORDER_RETRIES,
                description_markdown: Some(
                    "Keep the same delivery ID on every attempt so stores can recognize a retry.\n\nThe order example now creates the ID before the retry loop. Run `node --test tests/orders.test.ts` to see the store save one order even when the first two replies get lost.",
                ),
                now_unix: now - 8 * 60,
                ..open(
                    "req_relay_order_retries",
                    "order-retries",
                    "Prevent duplicate orders on retry",
                )
            },
        ),
        (
            owner.id.as_str(),
            SeedRequest {
                files: RELEASE,
                outcome: SeedRequestOutcome::Merged {
                    main_oid: main.main_oid.clone(),
                },
                now_unix: now - 7 * 86_400 - 3,
                ..SeedRequest::new(
                    "req_demo_accepted",
                    "release-checklist",
                    "Document the release checklist",
                    &public,
                    &initial,
                )
            },
        ),
        (
            CONTRIBUTOR_ID,
            SeedRequest {
                files: &[(
                    "/src/redirect.ts",
                    "export const redirect: RequestRedirect = 'follow'\n",
                )],
                description_markdown: Some(
                    "Allow receivers to move without a configuration change. Closing this proposal because a redirect can forward event data to another host.",
                ),
                outcome: SeedRequestOutcome::Closed,
                now_unix: now - 5 * 86_400,
                ..open(
                    "req_demo_rejected",
                    "follow-redirects",
                    "Follow redirects during delivery",
                )
            },
        ),
        (
            owner.id.as_str(),
            SeedRequest {
                files: &[("/src/retry.ts", UPDATE_DEMO_RETRY_HELPER)],
                description_markdown: Some(
                    "Space out retries when a receiver recovers. The base delay grows by 250 ms per attempt up to two seconds. Jitter adds at most 124 ms.\n\n## Test notes\n\nRun `npm test`. The retry test injects the two ends of the random range so it can check the cap without sleeping.",
                ),
                revisions: BOUNDED_RETRY_REVISIONS,
                now_unix: now - 3 * 86_400,
                ..open(
                    "req_demo_ready",
                    "bounded-retry-timing",
                    "Add bounded retry timing",
                )
            },
        ),
        (
            MAINTAINER_ID,
            SeedRequest {
                files: &[("/internal/limits.ts", "export const replayBatchSize = 10\n")],
                description_markdown: Some(
                    "The settlement worker accepts ten invoices per window. Waiting for the next replay sample before we lower the default.\n\n## Test notes\n\nQueue eleven invoices and check that the last one stays queued after a single run.",
                ),
                now_unix: now - 86_400,
                ..SeedRequest::new(
                    "req_demo_held",
                    "invoice-window",
                    "Match replay batches to the invoice window",
                    &full,
                    &private,
                )
            },
        ),
        (
            owner.id.as_str(),
            SeedRequest {
                files: &[(
                    "/internal/cutover.md",
                    "# Cutover\n\nDrain pending invoice events and record the last acknowledged ID before switching workers.\n",
                )],
                description_markdown: Some(
                    "Still need a rollback step for partially drained queues.",
                ),
                outcome: SeedRequestOutcome::Draft,
                now_unix: now - 7200,
                ..SeedRequest::new(
                    "req_demo_working",
                    "cutover",
                    "Plan the invoice worker cutover",
                    &full,
                    &private,
                )
            },
        ),
        (
            CONTRIBUTOR_ID,
            SeedRequest {
                files: &[(
                    "/docs/headers.md",
                    "# Delivery headers\n\nUse `webhook-event` for routing and `idempotency-key` for deduplication. Two orders may share an event type but have different keys.\n",
                )],
                description_markdown: Some(
                    "The order example uses both headers. This explains which one belongs in a unique index.\n\n## Test notes\n\nReplay the order in `examples/orders.ts` twice and compare the keys.",
                ),
                now_unix: now - 3600,
                ..open(
                    "req_relay_headers",
                    "delivery-headers",
                    "Explain which header identifies a duplicate",
                )
            },
        ),
        (
            CONTRIBUTOR_ID,
            SeedRequest {
                files: &[(
                    "/docs/timeout.md",
                    "# Timeouts\n\nA missing response does not tell us whether the receiver processed the order. Reuse the event ID on the next attempt.\n",
                )],
                description_markdown: Some(
                    "A merchant saw two orders after replacing the key on a timeout. I added a note to the delivery guide.\n\n## What I tested\n\nReplayed one order against the sample receiver.\n\n## Not tested\n\nMultiple workers replaying the same order concurrently.",
                ),
                now_unix: now - 9 * 3600,
                ..open(
                    "req_relay_timeout_guide",
                    "timeout-guide",
                    "Explain why a timed-out delivery can still create an order",
                )
            },
        ),
        (
            MAINTAINER_ID,
            SeedRequest {
                files: &[(
                    "/examples/receipt.ts",
                    "export const received = (response: Response) => response.status === 204\n",
                )],
                now_unix: now - 12 * 3600,
                ..open("req_relay_receipt", "receipt", "Recognize an empty receipt")
            },
        ),
    ] {
        seed_request(state, &mut roots, (author, &repo), request).await?;
    }
    asked_requests::relay(&mut roots, owner, repo_id, now)?;
    save_requests(state, roots).await?;
    request_discussion_gallery::seed_request_discussion_gallery(&state.metadata, now - 2 * 86_400)
        .await?;
    request_discussion_gallery::relay(&state.metadata, &owner.id, now).await?;

    for (parent, id, name, title, files, notes, author, hours) in [
        (
            "req_demo_ready",
            "req_relay_delivery",
            "redeliver",
            "Retry server errors up to three times",
            &[("/src/deliver.ts", DELIVERY)] as &SeedFiles,
            relay_media::DELIVERY_NOTES,
            CONTRIBUTOR_ID,
            36,
        ),
        (
            "req_relay_delivery",
            "req_relay_delivery_test",
            "stop-on-client-errors",
            "Cover a client error during a retry",
            &[("/tests/deliver.test.ts", DELIVERY_TEST)],
            "A receiver can recover and reject the payload. Run `npm test` to confirm the third response remains unused after the 400.",
            CONTRIBUTOR_ID,
            20,
        ),
        (
            "req_relay_delivery",
            "req_relay_attempts",
            "track-attempts",
            "Report the status of every delivery attempt",
            &[("/src/track.ts", ATTEMPTS)],
            "Expose the status before the next delay so callers can count retries without reading the body.\n\n## Test notes\n\nReturn two 503s followed by a 204. The observer should receive all three codes in order.",
            MAINTAINER_ID,
            18,
        ),
        (
            "req_relay_attempts",
            "req_relay_trace",
            "trace-delivery",
            "Show the retry sequence in a delivery trace",
            &[("/examples/trace.ts", TRACE)],
            "Use the observer to print a compact trace for a single ping.\n\n## Test notes\n\nA receiver that recovers on the second attempt should produce `503 → 204`. A healthy receiver should produce just `204`.",
            owner.id.as_str(),
            4,
        ),
    ] {
        let base = native::parent_base(state, parent).await?;
        let request = SeedRequest {
            files,
            description_markdown: Some(notes),
            now_unix: now - hours * 3600,
            ..SeedRequest::new(id, name, title, &public, &base)
        };
        let mut child = requests.clone();
        seed_request(state, &mut child, (author, &repo), request).await?;
        save_requests(state, child).await?;
        if id == "req_relay_delivery" {
            attention(state, repo_id, now).await?;
        }
    }
    Ok(())
}

async fn attention(state: &AppState, repo_id: &str, now: u64) -> Result<(), ApiError> {
    use RequestAttentionAction::{Claim, Settle, Snooze, Wait};

    let repo = state
        .metadata
        .repositories()
        .repository_record(repo_id)
        .await?
        .ok_or_else(|| ApiError::internal_message("missing seeded Relay repository"))?;
    let requests = state.metadata.requests();
    for (id, action) in [
        ("req_relay_order_retries", Claim),
        ("req_relay_delivery", Claim),
        ("req_demo_held", Wait),
        (
            "req_relay_timeout",
            Snooze {
                until_unix: now + 86_400,
            },
        ),
        ("req_relay_batch", Settle),
    ] {
        let request = requests
            .request_by_id(id)
            .await?
            .ok_or_else(|| ApiError::internal_message(format!("missing seeded request {id}")))?;
        if action == Claim {
            crate::use_cases::request_checks::checks_view(state, &repo, &request).await?;
        }
        requests
            .apply_request_attention(ApplyRequestAttentionCommand {
                repo_id: repo.id.clone(),
                request_id: request.id,
                actor_user_id: repo.owner_user_id.clone(),
                expected_activity_version: request.activity_version,
                action,
                now_unix: now,
            })
            .await?;
    }
    Ok(())
}
