import assert from 'node:assert/strict'
import { AsyncLocalStorage } from 'node:async_hooks'
import { setImmediate as tick } from 'node:timers/promises'
import test from 'node:test'
import { createCachedResource, handOverPageResources, receivePageResources, type HandedOverResources } from './cached-resource'
import { perPage, servePagesFor } from './page-state'
import { activateViewer, getCurrentViewerId, whenViewerActive } from './viewer-state'

const requests = new AsyncLocalStorage<object>()
servePagesFor(() => {
  const request = requests.getStore()
  if (!request) throw new Error('No request is being answered.')
  return request
})
const answer = <T>(render: () => T) => requests.run({}, render)

const notes = createCachedResource<{ text: string }>({ name: 'notes', maxEntries: 4 })
const seen = perPage(() => new Set<string>())

test('pages answered at the same time never see each other\'s viewer, values, loads or subscribers', async () => {
  const viewers = ['owner', 'member', 'outsider', null]
  const arrived: Array<() => void> = []
  const everyone = async () => {
    await new Promise<void>((resolve) => {
      arrived.push(resolve)
      if (arrived.length === viewers.length) for (const release of arrived.splice(0).reverse()) release()
    })
    await tick()
  }
  const pages = await Promise.all(viewers.map((viewer) => answer(async () => {
    const waiting = whenViewerActive(500)
    await everyone()
    activateViewer(viewer)
    let updates = 0
    notes.subscribe('shared identity', () => updates++)
    const loads = await Promise.all([1, 2].map(() => notes.load('shared identity', '1', async () => {
      await everyone()
      return { text: `for ${viewer}` }
    })))
    seen().add(String(viewer))
    await everyone()
    return {
      viewer: getCurrentViewerId(),
      waited: await waiting,
      loads: loads.map(({ text }) => text),
      seen: [...seen()],
      updates,
      handedOver: handOverPageResources(),
    }
  })))
  assert.deepEqual(pages, viewers.map((viewer) => ({
    viewer,
    waited: viewer,
    loads: [`for ${viewer}`, `for ${viewer}`],
    seen: [String(viewer)],
    updates: 2,
    handedOver: { notes: [{ identity: ['shared identity'], value: { text: `for ${viewer}` }, version: '1' }] },
  })))
})

test('page state used on the server outside a request fails instead of sharing', () => {
  assert.throws(() => notes.peek('shared identity'), /No request is being answered/)
  assert.throws(() => getCurrentViewerId(), /No request is being answered/)
  assert.throws(() => seen(), /No request is being answered/)
})

test('two resources under one name fail before the browser can mix up their values', () => {
  const twin = createCachedResource<{ text: string }>({ name: 'notes', maxEntries: 1 })
  answer(() => {
    notes.write('a', { text: 'first' })
    assert.throws(() => twin.write('a', { text: 'second' }), /named notes/)
  })
})

test('the browser receives what the server rendered, and nothing that was still loading or had failed', async () => {
  let handedOver: HandedOverResources = {}
  await answer(async () => {
    await notes.load('scope\0ready', '7', async () => ({ text: 'ready' }))
    await notes.ensure('scope\0failed', '', () => Promise.reject(new Error('connect ECONNREFUSED api.internal')))
    const slow = notes.ensure('scope\0slow', '', () => new Promise(() => {}))
    handedOver = handOverPageResources()
    assert.equal(await slow, null)
    assert.equal(notes.getServerSnapshot('scope\0failed').error, null)
    assert.equal(notes.getServerSnapshot('scope\0slow').value, null)
    let late = 0
    assert.equal(await notes.ensure('scope\0late', '', async () => { late++; return { text: 'late' } }), null)
    assert.equal(late, 0, 'nothing loads once the page is being rendered')
  })
  assert.doesNotMatch(JSON.stringify(handedOver), /ECONNREFUSED|failed|slow/)

  await answer(async () => {
    receivePageResources(handedOver)
    let loads = 0
    const value = await notes.ensure('scope\0ready', '7', async () => { loads++; return { text: 'again' } })
    assert.deepEqual([value, loads], [{ text: 'ready' }, 0])
  })
})
