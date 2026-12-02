import assert from 'node:assert/strict'
import test from 'node:test'
import type { RequestDetailResponse, RequestSummaryResponse } from '@/api/types.generated'
import { requestDetailSections } from './request-detail-model'

const ASK = {
  handle: 'r-3',
  number: 3,
  origin: { kind: 'native' },
  text_markdown: 'Login hangs after 30s',
  asked_at_unix: 1,
  suggested_branch_name: 'login-times-out',
} as const satisfies RequestSummaryResponse['ask']

const CHANGE = {
  branch_name: 'login-times-out',
  base: { kind: 'main', review_base_oid: 'base' },
  base_version: 1,
  stack_status: 'main',
  stack_depth: 0,
  main_ancestor_oid: 'base',
  head_oid: 'head',
  pushed_at_unix: 2,
} as const satisfies RequestSummaryResponse['change']

test('an ask with no change shows how to start one, and CI shows only for an open change', () => {
  const asked = requestDetailSections(detail({ change: null }))
  assert.equal(asked.changes, false)
  assert.equal(asked.checks, false)
  assert.deepEqual(asked.changeCommands, {
    attach: 'scope request start login-times-out --for r-3',
    resolve: 'scope request start login-times-out --resolves r-3',
  })

  const started = requestDetailSections(detail({ change: CHANGE, state: 'Open' }))
  assert.equal(started.changes, true)
  assert.equal(started.checks, true)
  assert.deepEqual(started.changeCommands, {
    attach: null,
    resolve: 'scope request start login-times-out --resolves r-3',
  })

  assert.deepEqual(requestDetailSections(detail({ change: null }, { can_attach_change: false })).changeCommands, {
    attach: null,
    resolve: 'scope request start login-times-out --resolves r-3',
  })
  assert.equal(requestDetailSections(detail({ change: null, state: 'Closed' })).changeCommands, null)
  assert.equal(requestDetailSections(detail({ change: CHANGE, state: 'Merged' })).changeCommands, null)
  assert.equal(requestDetailSections(detail({ change: CHANGE }, { can_read_change: false })).changes, false)
  const closed = requestDetailSections(detail({ change: CHANGE, state: 'Closed', closed_at_unix: 3 }))
  assert.equal(closed.changes, true)
  assert.equal(closed.checks, false)
})

test('resolution progress appears only once something resolves the request', () => {
  assert.equal(requestDetailSections(detail({}, {}, { total: 0, merged: 0, open: 0 })).resolution, null)
  assert.equal(
    requestDetailSections(detail({}, {}, { total: 3, merged: 2, open: 1 })).resolution?.label,
    '2 of 3 resolving requests merged',
  )
  assert.equal(
    requestDetailSections(detail({}, {}, { total: 1, merged: 0, open: 1 })).resolution?.label,
    '0 of 1 resolving request merged',
  )
})

function detail(
  request: Partial<RequestSummaryResponse>,
  permissions: Partial<RequestSummaryResponse['permissions']> = {},
  resolution_rollup: RequestDetailResponse['resolution_rollup'] = { total: 0, merged: 0, open: 0 },
): Pick<RequestDetailResponse, 'request' | 'resolution_rollup'> {
  return {
    request: {
      ask: ASK,
      change: null,
      state: 'Asked',
      closed_at_unix: null,
      ...request,
      permissions: { can_attach_change: true, can_read_change: true, ...permissions },
    } as RequestSummaryResponse,
    resolution_rollup,
  }
}
