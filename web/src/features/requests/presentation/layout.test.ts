import assert from 'node:assert/strict'
import { test } from 'node:test'
import { parseLayout } from './layout'

test('only known components and literal content reach the application renderer', () => {
  const demos = { inspect: '<script>draw()</script>' }
  const html = '<article><scope-demo name="inspect"/><footer><scope-merge/></footer></article>'
  const nodes = parseLayout({ html, demos })
  assert.ok(!JSON.stringify(nodes).includes('draw()'))
  for (const extra of ['<img src="/private"/>', '<div hidden></div>', '<scope-merge/>', '<scope-demo name="constructor"/>', '<script>draw()</script>', '<scope-status value="ready"/>', '<ul><li>one<li>two</li></li></ul>']) {
    assert.throws(() => parseLayout({ html: html + extra, demos }))
  }
})
