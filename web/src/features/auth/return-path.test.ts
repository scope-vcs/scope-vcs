import assert from 'node:assert/strict'
import test from 'node:test'
import { authReturnPath } from './return-path'

test('a terminal sign-in keeps its request while external and disguised redirects stay on Scope', () => {
  const terminal = '/cli-login?request_id=cli_browser_123'
  assert.equal(authReturnPath(terminal), terminal)
  assert.equal(authReturnPath('/settings#cli-access'), '/settings#cli-access')
  for (const target of ['https://outside.example', '//outside.example', '/\\outside.example', '/a/..//outside.example']) {
    assert.equal(authReturnPath(target), '/')
  }
})
