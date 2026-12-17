import assert from 'node:assert/strict'
import { test } from 'node:test'
import { parseHome } from './home-layout'

test('a local home preview can only navigate within the repository and cannot style the app shell', () => {
  const [link] = parseHome('<a href="scope:requests/req_1" style="font-size:18px">Review</a>')
  assert.ok(link && typeof link !== 'string' && link.destination === 'requests/req_1')
  for (const html of [
    '<a href="scope:requests/%2e%2e">Outside</a>', '<a href="javascript:alert(1)">Run</a>',
    '<div style="background-color:url(/log)">Phone home</div>', '<p style="position:fixed">Cover</p>',
    '<scope-requests view="private"/>', '<a href="scope:code"><scope-updates/></a>',
    '<p onclick="alert(1)">Click</p>', '<script>alert(1)</script>',
  ]) assert.throws(() => parseHome(html))
})
