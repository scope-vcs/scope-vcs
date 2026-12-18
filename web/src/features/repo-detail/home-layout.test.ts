import assert from 'node:assert/strict'
import { test } from 'node:test'
import { parseHome } from './home-layout'

test('a local home preview can only navigate within the repository and cannot style the app shell', () => {
  const [link] = parseHome('<a href="scope:requests/req_1" style="font-size:18px;color:var(--accent);background-color:#123456">Review</a>')
  assert.ok(link && typeof link !== 'string' && link.destination === 'requests/req_1')
  assert.equal(link.style?.color, 'var(--theme-accent)')
  assert.equal(link.style.backgroundColor, '#123456')
  const [highlight] = parseHome('<p style="background-color:var(--accent)">Highlighted</p>')
  assert.ok(highlight && typeof highlight !== 'string')
  assert.equal(highlight.style?.backgroundColor, 'var(--accent)')
  const [section] = parseHome('<section style="display:flex;color:#123456;background-color:var(--foreground)"><div><scope-files/></div></section>')
  assert.ok(section && typeof section !== 'string')
  assert.deepEqual(section.style, { display: 'flex' })
  assert.equal(parseHome('<div><scope-clone/><scope-projection/></div>').length, 1)
  for (const html of [
    '<scope-files style="color:var(--accent)"/>', '<p style="color:var(--foreground, red)">Fallback</p>',
    '<a href="scope:requests/%2e%2e">Outside</a>', '<a href="javascript:alert(1)">Run</a>',
    '<div style="background-color:url(/log)">Phone home</div>', '<p style="position:fixed">Cover</p>',
    '<scope-requests view="private"/>', '<a href="scope:code"><scope-updates/></a>',
    '<p onclick="alert(1)">Click</p>', '<script>alert(1)</script>',
  ]) assert.throws(() => parseHome(html))
})
