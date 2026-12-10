import * as assert from 'node:assert/strict'
import { afterEach, mock, test } from 'node:test'
import type { RepoChangeEvent } from '@/api/types.generated'
import { FakePage } from '../../lib/page-visibility-test-fixtures'
import {
  parseRepoStreamMessage,
  reconnectDelay,
  runRepoEventStream,
  runVisibleRepoEventStream,
  streamRepoEvents,
  takeSseMessages,
  type RepoStreamEnd,
} from './repo-event-stream'

const TEST_INCARNATION_ID = 'repoi-owner-repo'

const event = (version: number, reason = 'changed', repo_id = 'owner/repo') =>
  ({
    incarnation_id: TEST_INCARNATION_ID,
    kind: { RepositoryChanged: { reason } },
    repo_id,
    version,
  }) satisfies RepoChangeEvent
const originalFetch = globalThis.fetch

afterEach(() => {
  globalThis.fetch = originalFetch
})

test('SSE parsing returns explicit validated outcomes', () => {
  assert.deepEqual(
    parseRepoStreamMessage(
      'event: repo-change\ndata: {"repo_id":"owner/repo","incarnation_id":"repoi-owner-repo","version":2,"kind":{"RepositoryChanged":{"reason":"visibility-changed"}}}',
    ),
    { type: 'event', event: event(2, 'visibility-changed') },
  )
  assert.deepEqual(
    parseRepoStreamMessage(
      'event: repo-change\ndata: {"repo_id":"owner/repo","incarnation_id":"repoi-owner-repo","version":3,"kind":{"GitHubWorkflowRunChanged":{"github_run_id":7}}}',
    ),
    {
      type: 'event',
      event: {
        incarnation_id: TEST_INCARNATION_ID,
        kind: { GitHubWorkflowRunChanged: { github_run_id: 7 } },
        repo_id: 'owner/repo',
        version: 3,
      },
    },
  )
  assert.deepEqual(parseRepoStreamMessage(': keep-alive'), { type: 'ignored' })
  assert.deepEqual(parseRepoStreamMessage('event: other\ndata: {}'), { type: 'ignored' })
  assert.deepEqual(
    parseRepoStreamMessage('event: repo-change\ndata: {'),
    { type: 'protocol-error', failureClass: 'json-syntax', issuePath: '/data' },
  )
  const invalid = parseRepoStreamMessage(
    'event: repo-change\ndata: {"repo_id":"owner/repo","incarnation_id":"repoi-owner-repo","version":2,"kind":{"RequestTimelineChanged":{"request_id":"request-1"}}}',
  )
  assert.equal(invalid.type, 'protocol-error')
  assert.equal(invalid.failureClass, 'schema')
  assert.deepEqual(
    parseRepoStreamMessage(
      'event: error\ndata: {"code":"service_unavailable","message":"retry","retryable":true}',
    ),
    {
      type: 'stream-error',
      error: {
        code: 'service_unavailable',
        message: 'retry',
        retryable: true,
      },
    },
  )
  assert.deepEqual(takeSseMessages('event: one\n\nevent: two'), {
    messages: ['event: one'],
    rest: 'event: two',
  })
})

test('reconnect delay doubles with jitter and caps at 30 seconds', () => {
  assert.deepEqual(
    [0, 1, 2, 3, 4, 5].map((attempt) => reconnectDelay(attempt, 0)),
    [2_000, 4_000, 8_000, 16_000, 30_000, 30_000],
  )
  assert.equal(reconnectDelay(0, 1), 2_500)
  assert.equal(reconnectDelay(4, 1), 30_000)
})

test('stream connection errors use the generated public error contract', async () => {
  const onEvent = mock.fn()
  const connection = {
    clerk_token_template: 'scope_api',
    event_stream_url: 'https://api.scope.test/v1/repos/owner/repo/events',
  }
  globalThis.fetch = async () => new Response(JSON.stringify({
    code: 'service_unavailable',
    message: 'retry later',
    retryable: true,
  }), {
    headers: { 'content-type': 'application/json' },
    status: 503,
  })
  assert.deepEqual(
    await streamRepoEvents(
      connection,
      async () => null,
      onEvent,
      new AbortController().signal,
    ),
    {
      type: 'stream-error',
      error: {
        code: 'service_unavailable',
        message: 'retry later',
        retryable: true,
      },
    },
  )

  globalThis.fetch = async () => new Response(JSON.stringify({ message: 'bad' }), {
    headers: { 'content-type': 'application/json' },
    status: 503,
  })
  const invalid = await streamRepoEvents(
    connection,
    async () => null,
    onEvent,
    new AbortController().signal,
  )
  assert.equal(invalid.type, 'protocol-error')
  assert.equal(invalid.failureClass, 'schema')
  assert.equal(onEvent.mock.callCount(), 0)
})

test('stream recovery follows retryable, protocol, and terminal outcomes', async () => {
  const onEvent = mock.fn()
  const outcomes: RepoStreamEnd[] = [
    { type: 'protocol-error', failureClass: 'schema', issuePath: '/kind' },
    {
      type: 'stream-error',
      error: { code: 'service_unavailable', message: 'retry', retryable: true },
    },
    {
      type: 'stream-error',
      error: { code: 'forbidden', message: 'stopped', retryable: false },
    },
  ]
  const waits: number[] = []
  const diagnostics: unknown[] = []
  await runRepoEventStream({
    connect: async () => outcomes.shift()!,
    onDiagnostic: (diagnostic) => diagnostics.push(diagnostic),
    onEvent,
    onStopped: () => {},
    random: () => 0,
    signal: new AbortController().signal,
    wait: async (milliseconds) => { waits.push(milliseconds) },
  })

  assert.deepEqual(waits, [2_000, 4_000])
  assert.deepEqual(diagnostics, [
    { type: 'protocol-error', failureClass: 'schema', issuePath: '/kind' },
  ])
  assert.equal(onEvent.mock.callCount(), 0)
})

test('an expired stream token reconnects with a fresh token', async () => {
  const expired = 'event: error\ndata: {"code":"unauthorized","message":"token expired","retryable":false}\n\n'
  const delivered = `event: repo-change\ndata: ${JSON.stringify(event(2))}\n\n`
  for (const { firstStream, waits } of [
    { firstStream: expired, waits: [2_000] },
    { firstStream: delivered + expired, waits: [] },
  ]) {
    const controller = new AbortController()
    const tokens: Array<string | null> = []
    let tokenReads = 0
    const observedWaits: number[] = []
    globalThis.fetch = async (_input, init) => {
      tokens.push(new Headers(init?.headers).get('authorization'))
      const message = tokens.length === 1 ? firstStream : delivered
      return new Response(message, { headers: { 'content-type': 'text/event-stream' } })
    }
    await runRepoEventStream({
      connect: (deliver, signal) => streamRepoEvents(
        { event_stream_url: 'https://scope.test/events', clerk_token_template: 'scope' },
        async () => `test-token-${++tokenReads}`,
        deliver,
        signal,
      ),
      onEvent: () => { if (tokens.length === 2) controller.abort() },
      onStopped: () => {},
      signal: controller.signal,
      random: () => 0,
      wait: async milliseconds => { observedWaits.push(milliseconds) },
    })
    assert.deepEqual(tokens, ['Bearer test-token-1', 'Bearer test-token-2'])
    assert.deepEqual(observedWaits, waits)
  }
})

test('a hidden page closes the stream and backstop, then reconnects from the synced position when shown', async () => {
  const page = new FakePage()
  const online = new EventTarget()
  let syncedThroughUnixMs = 100
  const connections: { since: number; signal: AbortSignal }[] = []
  const backstops: { stopped: boolean }[] = []
  const resync = mock.fn()
  const stop = runVisibleRepoEventStream({
    connect: (_deliver, signal) => {
      connections.push({ since: syncedThroughUnixMs, signal })
      return new Promise<RepoStreamEnd>((resolve) => {
        signal.addEventListener('abort', () => resolve({ type: 'transport' }), { once: true })
      })
    },
    every: (_run, milliseconds) => {
      assert.equal(milliseconds, 10 * 60_000)
      const backstop = { stopped: false }
      backstops.push(backstop)
      return () => { backstop.stopped = true }
    },
    onEvent: () => {},
    resync,
    visibility: { document: page, restartOnOnline: true, window: online },
  })
  await Promise.resolve()
  assert.equal(connections.length, 1)
  assert.equal(backstops.length, 1)

  syncedThroughUnixMs = 250
  page.show('hidden')
  assert.equal(connections[0]!.signal.aborted, true)
  assert.equal(backstops[0]!.stopped, true)
  await new Promise((resolve) => setImmediate(resolve))
  assert.equal(connections.length, 1, 'a hidden page holds no stream open')

  page.show('visible')
  await Promise.resolve()
  assert.equal(connections.length, 2)
  assert.equal(connections[1]!.since, 250)
  assert.equal(connections[1]!.signal.aborted, false)
  assert.equal(backstops.length, 2)
  assert.equal(backstops[1]!.stopped, false)

  online.dispatchEvent(new Event('online'))
  await Promise.resolve()
  assert.equal(connections[1]!.signal.aborted, true)
  assert.equal(connections.length, 3, 'reconnecting online skips the pending backoff')

  stop()
  assert.equal(connections[2]!.signal.aborted, true)
  assert.equal(backstops.every(({ stopped }) => stopped), true)
  assert.equal(resync.mock.callCount(), 0, 'pausing is not a stream failure')
})
