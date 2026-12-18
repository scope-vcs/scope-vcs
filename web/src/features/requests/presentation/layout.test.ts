import assert from 'node:assert/strict'
import { test } from 'node:test'
import { parseLayout } from './layout'

test('only known components and literal content reach the application renderer', () => {
  const demos = { inspect: '<script>draw()</script>' }
  const html = `<article style="color:var(--background)">
    <h1 style="color:var(--accent);background-color:var(--surface)">Inspect</h1>
    <footer><scope-clone/><scope-merge/></footer>
  </article><scope-projection/><scope-demo name="inspect"/>`
  const { nodes } = parseLayout({ html, demos })
  assert.ok(!JSON.stringify(nodes).includes('draw()'))
  const [article] = nodes
  assert.ok(article && typeof article !== 'string' && 'tag' in article)
  assert.equal(article.style?.color, undefined)
  const [heading] = article.children
  assert.ok(heading && typeof heading !== 'string' && 'tag' in heading)
  assert.deepEqual(heading.style, { color: 'var(--theme-accent)', backgroundColor: 'var(--surface)' })
  for (const extra of [
    '<scope-checks style="color:var(--accent)"/>', '<div style="color:#123456"></div>',
    '<p style="color:var(--theme-accent)">Private token</p>', '<p style="color:var(--accent);display:none">Hidden</p>',
    '<img src="/private"/>', '<div hidden></div>', '<scope-merge/>', '<scope-demo name="constructor"/>', '<script>draw()</script>', '<scope-status value="ready"/>', '<ul><li>one<li>two</li></li></ul>',
  ]) {
    assert.throws(() => parseLayout({ html: html + extra, demos }))
  }
})
