import assert from 'node:assert/strict'
import test from 'node:test'
import { createBrowserDrawer } from './markdown-browser-drawer'

class FakeWorker extends EventTarget {
  ended = false
  constructor(starts: boolean) {
    super()
    queueMicrotask(() => this.dispatchEvent(starts ? new MessageEvent('message', { data: 'ready' }) : new Event('error')))
  }

  postMessage({ source }: { source: string }) {
    if (source !== 'never ends') queueMicrotask(() => this.dispatchEvent(new MessageEvent('message', { data: source })))
  }

  terminate() {
    this.ended = true
  }
}

const open = () => new AbortController().signal

function drawer(starts: boolean[]) {
  const workers: FakeWorker[] = []
  const { draw } = createBrowserDrawer(() => {
    const worker = new FakeWorker(starts[workers.length] ?? true)
    workers.push(worker)
    return worker as unknown as Worker
  }, { idleMs: 1, longestDrawingMs: 20, startRetryDelaysMs: [1, 1] })
  return { draw, workers }
}

test('a text that never ends is stopped and the next one is drawn', async () => {
  const { draw, workers } = drawer([])
  assert.deepEqual(await Promise.all([draw({ source: 'never ends' }, open()), draw({ source: 'next' }, open())]), [{ kind: 'failed' }, 'next'])
  assert.deepEqual(workers.map(({ ended }) => ended), [true, false])
})

test('a page someone left frees the worker, and a worker that did not load is tried again', async () => {
  const { draw } = drawer([false, false, true])
  const left = new AbortController()
  const abandoned = draw({ source: 'never ends' }, left.signal)
  const next = draw({ source: 'next' }, open())
  left.abort(new Error('left'))
  await assert.rejects(abandoned, /left/)
  assert.equal(await next, 'next')
  await assert.rejects(drawer([false, false, false]).draw({ source: 'any' }, open()))
})
