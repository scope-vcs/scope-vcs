import assert from 'node:assert/strict'
import test from 'node:test'
import { requestWorkspaceAsksDeferred } from './request-workspace-model'

test('the collapsed or focused rail defers asks on a request until the rail opens or the list shows', () => {
  const base = { collapsed: true, focus: false, railOpened: false, selectedId: 'request-1' }
  assert.equal(requestWorkspaceAsksDeferred(base), true)
  assert.equal(requestWorkspaceAsksDeferred({ ...base, collapsed: false, focus: true }), true)
  assert.equal(requestWorkspaceAsksDeferred({ ...base, railOpened: true }), false)
  assert.equal(requestWorkspaceAsksDeferred({ ...base, collapsed: false }), false)
  assert.equal(requestWorkspaceAsksDeferred({ ...base, selectedId: undefined }), false)
})
