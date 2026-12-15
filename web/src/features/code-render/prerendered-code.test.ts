import assert from 'node:assert/strict'
import test from 'node:test'
import { createPrerenderedHostCache } from './prerendered-code'

test('prerendered host cache retains multiple large detached files without stealing connected hosts', () => {
  const cache = createPrerenderedHostCache<{ id: string; isConnected: boolean }>()
  const largeA = `<pre>${'a'.repeat(300_000)}</pre>`
  const largeB = `<pre>${'b'.repeat(250_000)}</pre>`
  const hostA = { id: 'a', isConnected: false }
  const hostB = { id: 'b', isConnected: true }

  cache.remember(largeA, hostA)
  cache.remember(largeB, hostB)

  assert.equal(cache.getDetached(largeA), hostA)
  assert.equal(cache.getDetached(largeB), undefined)
  hostB.isConnected = false
  assert.equal(cache.getDetached(largeB), hostB)
})

test('prerendered host cache evicts oldest entries when character budget is exceeded', () => {
  const cache = createPrerenderedHostCache<{ id: string; isConnected: boolean }>({
    maxChars: 100,
    maxEntries: 4,
  })
  const first = 'x'.repeat(60)
  const second = 'y'.repeat(60)
  cache.remember(first, { id: 'first', isConnected: false })
  cache.remember(second, { id: 'second', isConnected: false })

  assert.equal(cache.getDetached(first), undefined)
  assert.equal(cache.getDetached(second)?.id, 'second')
})
