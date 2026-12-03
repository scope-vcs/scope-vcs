import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { DatabaseSync } from 'node:sqlite'
import { buildProductReports } from './reports.mjs'
import { posthogRequest, syncProductReports } from './sync-reports.mjs'

const report = { key: 'activation', name: 'Activation', description: 'Fixture', query: { kind: 'DataTableNode', source: { kind: 'HogQLQuery', query: 'SELECT 1' } } }

function queryReport(key, events) {
  const report = buildProductReports({
    excludedUserIds: ['scope_usr_internal'], excludedRepositoryIds: ['repoi_internal'],
  }).find((item) => item.key === key)
  const database = new DatabaseSync(':memory:')
  try {
    const seconds = (timestamp) => Date.parse(`${timestamp.replace(' ', 'T')}Z`) / 1000
    const conditional = (name, arity, step, result) => database.aggregate(name, { start: () => [], step, result, varargs: arity === undefined })
    const pick = (level, values) => {
      if (!values.length) return null
      const sorted = values.toSorted((left, right) => left - right)
      const position = level * (sorted.length - 1)
      const lower = Math.floor(position)
      const upper = Math.ceil(position)
      return sorted[lower] + (sorted[upper] - sorted[lower]) * (position - lower)
    }
    database.function('now', () => '2026-10-21 12:00:00')
    database.function('toFloat', (value) => value === null ? null : Number(value))
    database.function('toString', (value) => value === null ? null : String(value))
    database.function('notEmpty', (value) => value !== null && value !== '' ? 1 : 0)
    database.function('greatest', (left, right) => Math.max(left, right))
    database.function('dateDiff', (unit, start, end) => start === null || end === null ? null : seconds(end) - seconds(start))
    conditional('countIf', 1, (count, condition) => condition ? [...count, 1] : count, (count) => count.length)
    conditional('minIf', 2, (values, value, condition) => condition ? [...values, value] : values,
      (values) => values.length ? values.reduce((left, right) => (right < left ? right : left)) : null)
    conditional('avgIf', 2, (values, value, condition) => condition ? [...values, value] : values,
      (values) => values.length ? values.reduce((total, value) => total + value, 0) / values.length : null)
    conditional('quantile', 2, (values, level, value) => [...values, [level, value]],
      (values) => values.length ? pick(values[0][0], values.map(([, value]) => value)) : null)
    conditional('quantileIf', 3, (values, level, value, condition) => condition ? [...values, [level, value]] : values,
      (values) => values.length ? pick(values[0][0], values.map(([, value]) => value)) : null)
    database.exec('CREATE TABLE events (event TEXT, timestamp TEXT, distinct_id TEXT, properties TEXT)')
    const insert = database.prepare('INSERT INTO events VALUES (?, ?, ?, ?)')
    for (const { event, timestamp = '2026-10-20 12:00:00', distinctId = 'anonymous', ...properties } of events) {
      insert.run(event, timestamp, distinctId, JSON.stringify({ environment: 'production', ...properties }))
    }
    const sql = report.query.source.query
      .replace(/(quantileIf|quantile)\(([\d.]+)\)\(/g, '$1($2, ')
      .replace(/\b(\w+\.)?properties\.([A-Za-z0-9_$]+)/g, (_, table = '', name) => `json_extract(${table}properties, '$.${name}')`)
      .replace(/([\w.]+(?:\(\))?) ([+-]) INTERVAL (\d+) DAY/g, "datetime($1, '$2$3 days')")
    return database.prepare(sql).all().map((row) => ({ ...row }))
  } finally {
    database.close()
  }
}

test('browser geography counts scoped pageviews and retains missing location coverage', () => {
  const pageview = ({ event = '$pageview', ...properties } = {}) => ({
    event, source: 'browser',
    $geoip_country_name: 'United States', $geoip_subdivision_1_name: 'Texas', $geoip_city_name: 'Austin',
    ...properties,
  })
  assert.deepEqual(queryReport('browser-geography', [
    pageview(),
    pageview(),
    pageview({ timestamp: '2026-09-21 12:00:00' }),
    pageview({ $geoip_city_name: null }),
    pageview({ $geoip_country_name: 'Germany', $geoip_subdivision_1_name: 'Berlin', $geoip_city_name: 'Berlin' }),
    pageview({ $geoip_country_name: null, $geoip_subdivision_1_name: null, $geoip_city_name: null }),
    pageview({ $geoip_country_name: '', $geoip_subdivision_1_name: '', $geoip_city_name: '' }),
    pageview({ $geoip_country_name: undefined, $geoip_subdivision_1_name: undefined, $geoip_city_name: undefined }),
    pageview({ environment: 'test' }),
    pageview({ source: 'server' }),
    pageview({ event: 'frontend_error' }),
    pageview({ timestamp: '2026-09-21 11:59:59' }),
    pageview({ distinctId: 'scope_usr_internal' }),
    pageview({ repository_id: 'repoi_internal' }),
  ]), [
    { country: 'United States', region: 'Texas', city: 'Austin', pageviews: 3 },
    { country: 'Unknown', region: 'Unknown', city: 'Unknown', pageviews: 3 },
    { country: 'Germany', region: 'Berlin', city: 'Berlin', pageviews: 1 },
    { country: 'United States', region: 'Texas', city: 'Unknown', pageviews: 1 },
  ])
})

test('run log timing reports percentiles and stored share per trigger for the last week', () => {
  const timing = (trigger, durationMs, source = 'stored', properties = {}) => ({
    event: 'runs:log_timing', trigger, duration_ms: durationMs, log_source: source, ...properties,
  })
  assert.deepEqual(queryReport('run-log-timing', [
    ...[100, 200, 300, 400].map((duration, index) => timing('job_click', duration, index === 0 ? 'fetched' : 'stored')),
    timing('page_load', 900),
    timing('job_click', 9000, 'stored', { timestamp: '2026-10-14 11:59:59' }),
    timing('job_click', 9000, 'stored', { environment: 'test' }),
    timing('job_click', 9000, 'stored', { event: 'run_log_timing' }),
  ]), [
    { trigger: 'job_click', samples: 4, p50_ms: 250, p75_ms: 325, p95_ms: 385, stored_percent: 75 },
    { trigger: 'page_load', samples: 1, p50_ms: 900, p75_ms: 900, p95_ms: 900, stored_percent: 100 },
  ])
})

test('activation counts a first push into a joined repository as well as initializing one', () => {
  const journey = (user, created, steps) => [
    { event: 'account:user_create', distinctId: user, timestamp: created },
    ...steps.map(([event, timestamp]) => ({ event, distinctId: user, timestamp })),
  ]
  assert.deepEqual(queryReport('activation', [
    ...journey('scope_usr_creator', '2026-10-01 12:00:00', [
      ['cli:session_create', '2026-10-02 12:00:00'], ['repository:repository_initialize', '2026-10-03 12:00:00'],
    ]),
    ...journey('scope_usr_invitee', '2026-10-01 12:00:00', [
      ['cli:session_create', '2026-10-02 12:00:00'], ['repository:invite_accept', '2026-10-02 13:00:00'],
      ['repository:push_complete', '2026-10-08 12:00:00'],
    ]),
    ...journey('scope_usr_late', '2026-10-01 12:00:00', [
      ['cli:session_create', '2026-10-02 12:00:00'], ['repository:push_complete', '2026-10-08 12:00:01'],
    ]),
    ...journey('scope_usr_unauthenticated_push', '2026-10-01 12:00:00', [
      ['repository:push_complete', '2026-10-01 13:00:00'], ['cli:session_create', '2026-10-02 12:00:00'],
    ]),
    ...journey('scope_usr_recent', '2026-10-15 12:00:00', [
      ['cli:session_create', '2026-10-15 13:00:00'], ['repository:push_complete', '2026-10-15 14:00:00'],
    ]),
    ...journey('scope_usr_internal', '2026-10-01 12:00:00', [
      ['cli:session_create', '2026-10-02 12:00:00'], ['repository:push_complete', '2026-10-03 12:00:00'],
    ]),
  ]), [
    { step: 1, outcome: 'Account created', users: 4 },
    { step: 2, outcome: 'CLI authenticated', users: 4 },
    { step: 3, outcome: 'First push completed', users: 2 },
  ])
})

test('request completion reports percentile latencies, closes without merge, auto-merges and draft discussions', () => {
  const event = (name, requestId, timestamp, properties = {}) => ({
    event: name, request_id: requestId, timestamp, distinctId: 'scope_usr_author', ...properties,
  })
  assert.deepEqual(queryReport('request-completion', [
    event('discussion:discussion_create', 'req_draft_discussed', '2026-10-01 10:00:00'),
    event('request:request_submit', 'req_draft_discussed', '2026-10-01 12:00:00'),
    event('request:request_merge', 'req_draft_discussed', '2026-10-01 13:00:00', { merge_mode: 'manual' }),
    event('request:request_submit', 'req_auto_merged', '2026-10-02 12:00:00'),
    event('discussion:discussion_create', 'req_auto_merged', '2026-10-02 12:30:00'),
    event('request:request_merge', 'req_auto_merged', '2026-10-02 14:00:00', { merge_mode: 'auto_merge' }),
    event('request:request_submit', 'req_closed', '2026-10-03 12:00:00'),
    event('request:request_close', 'req_closed', '2026-10-03 13:00:00', { outcome: 'closed' }),
    event('request:request_submit', 'req_reopened', '2026-10-04 12:00:00'),
    event('request:request_close', 'req_reopened', '2026-10-04 13:00:00', { outcome: 'closed' }),
    event('request:request_reopen', 'req_reopened', '2026-10-04 14:00:00'),
    event('request:request_merge', 'req_reopened', '2026-10-04 15:00:00', { merge_mode: 'manual' }),
    event('request:request_submit', 'req_open', '2026-10-05 12:00:00'),
    event('request:request_submit', 'req_stale', '2026-09-01 12:00:00'),
    event('request:request_merge', 'req_stale', '2026-10-05 12:00:00', { merge_mode: 'auto_merge' }),
    event('request:request_submit', 'req_internal', '2026-10-05 12:00:00', { repository_id: 'repoi_internal' }),
  ]), [{
    submitted_requests: 5, discussed_requests: 2, merged_requests: 3, auto_merged_requests: 1,
    closed_requests: 1, merge_percent: 60, close_percent: 20,
    p50_seconds_to_discussion: 900, p50_seconds_to_merge: 7200, p90_seconds_to_merge: 10080,
  }])
})

test('operation failures group by operation, reason and source with tail latency', () => {
  const failure = (durationMs, properties = {}) => ({
    event: 'operation:failure', operation: 'push', reason: 'conflict', source: 'git', duration_ms: durationMs, ...properties,
  })
  assert.deepEqual(queryReport('operation-failures', [
    ...[10, 20, 30, 40].map((duration) => failure(duration)),
    failure(5, { operation: 'login', reason: 'authentication_rejected', source: 'cli' }),
    failure(9000, { timestamp: '2026-09-21 11:59:59' }),
    failure(9000, { distinctId: 'scope_usr_internal' }),
    failure(9000, { event: 'operation:success' }),
  ]), [
    { operation: 'push', reason: 'conflict', source: 'git', failures: 4, p95_ms: 39 },
    { operation: 'login', reason: 'authentication_rejected', source: 'cli', failures: 1, p95_ms: 5 },
  ])
})

test('frontend diagnostics count unified error events by route, origin, kind and release for the last week', () => {
  const error = (properties = {}) => ({
    event: 'diagnostics:frontend_error', route_name: 'request', error_origin: 'window', error_kind: 'TypeError', release: 'v1', ...properties,
  })
  assert.deepEqual(queryReport('frontend-diagnostics', [
    error(), error(),
    error({ route_name: 'home', error_origin: 'promise', error_kind: 'Error', release: 'v2' }),
    error({ event: 'frontend_error' }),
    error({ timestamp: '2026-10-14 11:59:59' }),
  ]), [
    { route_name: 'request', error_origin: 'window', error_kind: 'TypeError', release: 'v1', errors: 2 },
    { route_name: 'home', error_origin: 'promise', error_kind: 'Error', release: 'v2', errors: 1 },
  ])
})

test('web vitals report fractional percentiles per route and metric for the last week', () => {
  const vital = (metric, value, properties = {}) => ({ event: 'diagnostics:web_vital', route_name: 'home', metric, value, ...properties })
  assert.deepEqual(queryReport('web-vitals', [
    ...[0.01, 0.02, 0.05, 0.25].map((value) => vital('CLS', value)),
    vital('LCP', 1200),
    vital('LCP', 9000, { timestamp: '2026-10-14 11:59:59' }),
    vital('LCP', 9000, { event: 'web_vital' }),
  ]), [
    { route_name: 'home', metric: 'CLS', samples: 4, p50: 0.035, p75: 0.1, p95: 0.22 },
    { route_name: 'home', metric: 'LCP', samples: 1, p50: 1200, p75: 1200, p95: 1200 },
  ])
})

test('request channels attribute lifecycle events, ratings and stacked share to their source', () => {
  const event = (name, source, properties = {}) => ({ event: `request:${name}`, source, ...properties })
  assert.deepEqual(queryReport('request-quality-and-channels', [
    event('request_start', 'cli', { is_stacked: true }),
    event('request_submit', 'cli', { is_stacked: false }),
    event('revision_create', 'cli', { is_stacked: true }),
    event('request_merge', 'cli', { is_stacked: false }),
    event('rating_create', 'cli', { score: 4 }),
    event('rating_create', 'cli', { score: 5 }),
    event('request_merge', 'auto_merge', { is_stacked: true }),
    event('request_close', 'web'),
    event('request_reopen', 'web'),
    event('request_start', 'cli', { is_stacked: true, timestamp: '2026-09-21 11:59:59' }),
  ]), [
    { channel: 'auto_merge', starts: 0, submits: 0, revisions: 0, merges: 1, closes: 0, reopens: 0, ratings: 0, avg_score: null, stacked_share_percent: 100 },
    { channel: 'cli', starts: 1, submits: 1, revisions: 1, merges: 1, closes: 0, reopens: 0, ratings: 2, avg_score: 4.5, stacked_share_percent: 50 },
    { channel: 'web', starts: 0, submits: 0, revisions: 0, merges: 0, closes: 1, reopens: 1, ratings: 0, avg_score: null, stacked_share_percent: null },
  ])
})

test('MCP tool usage counts calls and distinct actors with latency per tool, era and outcome', () => {
  const call = (distinctId, durationMs, properties = {}) => ({
    event: 'mcp:tool_call', distinctId, tool: 'request_view', protocol_era: 'modern', outcome: 'ok', duration_ms: durationMs, ...properties,
  })
  assert.deepEqual(queryReport('mcp-tool-usage', [
    call('scope_usr_a', 10), call('scope_usr_a', 20), call('scope_usr_b', 30),
    call('scope_usr_a', 50, { protocol_era: 'legacy', outcome: 'permission_denied' }),
    call('scope_usr_c', 9000, { timestamp: '2026-09-21 11:59:59' }),
    call('scope_usr_internal', 9000),
  ]), [
    { tool: 'request_view', protocol_era: 'modern', outcome: 'ok', calls: 3, unique_actors: 2, p50_ms: 20, p95_ms: 29 },
    { tool: 'request_view', protocol_era: 'legacy', outcome: 'permission_denied', calls: 1, unique_actors: 1, p50_ms: 50, p95_ms: 50 },
  ])
})

test('collaboration and churn details auto-merge, required check and invitation activity for the last month', () => {
  const event = (name, distinctId, properties = {}) => ({ event: name, distinctId, ...properties })
  assert.deepEqual(queryReport('collaboration-and-churn', [
    event('request:auto_merge_authorize', 'scope_usr_a'),
    event('request:auto_merge_authorize', 'scope_usr_b'),
    event('request:auto_merge_cancel', 'scope_usr_a'),
    event('request:auto_merge_stop', 'scope_system', { stop_reason: 'checks_failed' }),
    event('request:auto_merge_stop', 'scope_system', { stop_reason: 'checks_failed' }),
    event('request:auto_merge_stop', 'scope_system', { stop_reason: 'base_moved' }),
    event('github:required_checks_update', 'scope_usr_a', { check_count: 3 }),
    event('github:workflow_run_complete', 'scope_system', { conclusion: 'success' }),
    event('repository:invite_create', 'scope_usr_a', { invite_kind: 'email' }),
    event('request:auto_merge_authorize', 'scope_usr_c', { timestamp: '2026-09-21 11:59:59' }),
    event('request:auto_merge_cancel', 'scope_usr_internal'),
    event('request:request_merge', 'scope_usr_a'),
  ]), [
    { event: 'github:required_checks_update', detail: '3', events: 1, actors: 1 },
    { event: 'github:workflow_run_complete', detail: 'success', events: 1, actors: 1 },
    { event: 'repository:invite_create', detail: 'email', events: 1, actors: 1 },
    { event: 'request:auto_merge_authorize', detail: '', events: 2, actors: 2 },
    { event: 'request:auto_merge_cancel', detail: '', events: 1, actors: 1 },
    { event: 'request:auto_merge_stop', detail: 'checks_failed', events: 2, actors: 1 },
    { event: 'request:auto_merge_stop', detail: 'base_moved', events: 1, actors: 1 },
  ])
})

test('every product event emitted by the server or allowed through the browser privacy boundary feeds a report', () => {
  const source = (path) => readFileSync(new URL(`../../${path}`, import.meta.url), 'utf8')
  const serverSource = source('crates/scope-product-analytics/src/lib.rs').split('#[cfg(test)]\nmod tests')[0]
  const serverEvents = [...serverSource.matchAll(/"([a-z_]+:[a-z_]+)"/g)].map(([, name]) => name)
  const browserEvents = [...source('web/src/analytics/privacy.ts').matchAll(/capture\.event [!=]== '([^']+)'/g)].map(([, name]) => name)
  assert.ok(serverEvents.length > 0 && browserEvents.length > 0)
  const queries = buildProductReports().map((item) => item.query.source.query)
  const unreported = [...new Set([...serverEvents, ...browserEvents])]
    .filter((name) => !queries.some((query) => query.includes(`'${name}'`)))
  assert.deepEqual(unreported, [])
})

test('marketing routes relate install calls to action to pageviews on the same route', () => {
  const pageview = (routeName, properties = {}) => ({ event: '$pageview', route_name: routeName, ...properties })
  const click = (action, platform, properties = {}) => ({ event: 'marketing:cta_click', route_name: 'home', action, platform, ...properties })
  assert.deepEqual(queryReport('marketing-and-routes', [
    ...Array.from({ length: 4 }, () => pageview('home')),
    pageview('docs'),
    click('scroll_install', 'posix'),
    click('copy_install_command', 'posix'),
    click('copy_install_command', 'windows'),
    click('copy_install_command', 'posix', { timestamp: '2026-09-21 11:59:59' }),
    click('copy_install_command', 'posix', { event: 'cta_click' }),
  ]), [
    { route_name: 'home', pageviews: 4, install_scrolls: 1, posix_install_copies: 1, windows_install_copies: 1, install_copy_percent: 50 },
    { route_name: 'docs', pageviews: 1, install_scrolls: 0, posix_install_copies: 0, windows_install_copies: 0, install_copy_percent: 0 },
  ])
})

test('invalid queries stop publication before any dashboard or insight mutation', async () => {
  const calls = []
  const request = async (path) => { calls.push(path); throw new Error('invalid query') }
  await assert.rejects(syncProductReports(request, [report]), /invalid query/)
  assert.deepEqual(calls, ['query/'])
})

test('sync reuses tagged insights across pagination and preserves other dashboard associations', async () => {
  const calls = []
  const request = async (path, { method = 'GET', body } = {}) => {
    calls.push({ path, method, body })
    if (method === 'POST' && path === 'query/') return { results: [] }
    if (method === 'GET' && path === 'dashboards/') return { results: [], next: 'dashboards/?offset=1' }
    if (method === 'GET' && path === 'dashboards/?offset=1') return { results: [{ id: 9, name: 'Scope product outcomes' }], next: null }
    if (method === 'GET' && path === 'insights/?dashboards=%5B9%5D') return { results: [{ id: 12, tags: ['mine', 'scope-product-report:activation'], dashboards: [4, 9] }], next: null }
    if (method === 'PATCH' && path === 'insights/12/') return { id: 12 }
    throw new Error(`Unexpected ${method} ${path}`)
  }
  assert.equal((await syncProductReports(request, [report])).dashboardId, 9)
  const writes = calls.filter((call) => call.method === 'PATCH')
  assert.equal(writes.length, 1)
  assert.deepEqual(writes[0].body.dashboards, [4, 9])
  assert.deepEqual(writes[0].body.tags, ['mine', 'scope-product-report:activation'])
  assert.equal(calls.some((call) => call.method === 'POST' && call.path !== 'query/'), false)
})

test('missing reports create one dashboard and attach the new insight', async () => {
  const calls = []
  const request = async (path, { method = 'GET', body } = {}) => {
    calls.push({ path, method })
    if (method === 'POST' && path === 'query/') {
      assert.deepEqual(body.query, report.query.source)
      assert.equal(body.refresh, 'blocking')
      return { results: [] }
    }
    if (method === 'GET' && ['dashboards/', 'insights/?dashboards=%5B2%5D'].includes(path)) return { results: [], next: null }
    if (method === 'POST' && path === 'dashboards/') {
      assert.equal(body.name, 'Scope product outcomes')
      return { id: 2 }
    }
    if (method === 'POST' && path === 'insights/') {
      assert.deepEqual(body, {
        name: report.name, description: report.description, query: report.query,
        tags: ['scope-product-report:activation'], dashboards: [2],
      })
      return { id: 3, short_id: 'abc' }
    }
    throw new Error(`Unexpected ${method} ${path}`)
  }
  assert.deepEqual(await syncProductReports(request, [report]), {
    dashboardId: 2, insights: [{ key: 'activation', id: 3, shortId: 'abc' }],
  })
  assert.deepEqual(calls, [
    { path: 'query/', method: 'POST' },
    { path: 'dashboards/', method: 'GET' },
    { path: 'dashboards/', method: 'POST' },
    { path: 'insights/?dashboards=%5B2%5D', method: 'GET' },
    { path: 'insights/', method: 'POST' },
  ])
})

test('API transport refuses foreign pagination and reports upstream failure without leaking a body', async () => {
  const requests = []
  const request = posthogRequest({ apiKey: 'fixture-only', projectId: '123', fetchImpl: async (url, options) => {
    requests.push({ url, options })
    return new Response('private detail', { status: 403 })
  } })
  await assert.rejects(request('https://other.example/api/projects/123/'), /Unexpected/)
  await assert.rejects(request('../456/insights/'), /Unexpected/)
  assert.equal(requests.length, 0)
  await assert.rejects(request('insights/'), (error) => error.message.endsWith('HTTP 403') && !error.message.includes('private detail'))
  assert.equal(requests[0].options.redirect, 'error')
})

test('cohort exclusions reject SQL fragments and apply to every query before aggregation', () => {
  assert.throws(() => buildProductReports({ excludedUserIds: ["scope_usr_x' OR 1=1"] }), /Invalid/)
  const reports = buildProductReports({ excludedUserIds: ['scope_usr_internal'], excludedRepositoryIds: ['repoi_internal'] })
  assert.equal(new Set(reports.map((item) => item.key)).size, reports.length)
  for (const item of reports) {
    assert.match(item.query.source.query, /properties.environment = 'production'/)
    assert.match(item.query.source.query, /distinct_id NOT IN \('scope_usr_internal'\)/)
    assert.match(item.query.source.query, /coalesce\(properties.repository_id, ''\) NOT IN \('repoi_internal'\)/)
  }
  const completion = reports.find((item) => item.key === 'request-completion').query.source.query
  assert.match(completion, /s.request_id = e.properties.request_id/)
})
