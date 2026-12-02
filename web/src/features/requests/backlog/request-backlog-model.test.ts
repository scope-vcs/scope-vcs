import assert from 'node:assert/strict'
import test from 'node:test'
import { REQUEST_ASKS_SIDEBAR_FOLDED, requestAsksShown, requestBacklogSource } from './request-backlog-model'

const native = {
  handle: 'r-3',
  asker: { kind: 'user', user: { id: 'scope_usr_devon', handle: 'devon' } },
  origin: { kind: 'native' },
} as const
const imported = {
  handle: 'r-7',
  asker: { kind: 'github', account: { github_user_id: 1, login: 'octocat', account_type: 'user', avatar_url: null } },
  origin: { kind: 'github_issue', github_issue_number: 142, source_url: 'https://github.com/acme/demo/issues/142' },
} as const

test('an ask in search names its handle and asker, and adds the GitHub issue it came from', () => {
  assert.equal(requestBacklogSource(native), 'r-3 · devon')
  assert.equal(requestBacklogSource(imported), 'r-7 · octocat · GitHub #142')
  assert.equal(requestBacklogSource({ ...native, asker: null }), 'r-3')
})

test('the sidebar shows the first few asks until expanded, and always reaches the open ask', () => {
  const items = Array.from({ length: 12 }, (_, index) => ({ id: `req_${index}` }))
  assert.equal(requestAsksShown(items, false, undefined), REQUEST_ASKS_SIDEBAR_FOLDED)
  assert.equal(requestAsksShown(items.slice(0, 3), false, undefined), 3)
  assert.equal(requestAsksShown(items, false, 'req_8'), 9)
  assert.equal(requestAsksShown(items, false, 'req_2'), REQUEST_ASKS_SIDEBAR_FOLDED)
  assert.equal(requestAsksShown(items, true, undefined), 12)
})
