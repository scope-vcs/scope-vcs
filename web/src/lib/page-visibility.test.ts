import assert from 'node:assert/strict'
import test, { mock } from 'node:test'
import { pageHidden, runWhilePageVisible, whenPageVisible } from './page-visibility'
import { FakePage } from './page-visibility-test-fixtures'

function supervised(page: FakePage, options: { hiddenGraceMs?: number; restartOnOnline?: boolean; window?: EventTarget } = {}) {
  const runs: { stopped: boolean }[] = []
  const stop = runWhilePageVisible(() => {
    const run = { stopped: false }
    runs.push(run)
    return () => { run.stopped = true }
  }, { document: page, ...options })
  return { runs, stop }
}

test('work runs only while the page is visible and resumes when it returns', () => {
  const page = new FakePage()
  const { runs, stop } = supervised(page)
  assert.equal(runs.length, 1)
  page.show('hidden')
  assert.equal(runs[0]!.stopped, true)
  page.show('hidden')
  assert.equal(runs.length, 1)
  page.show('visible')
  assert.equal(runs.length, 2)
  assert.equal(runs[1]!.stopped, false)
  page.show('visible')
  assert.equal(runs.length, 2, 'a repeated visible event does not start a duplicate run')
  stop()
  assert.equal(runs[1]!.stopped, true)
  page.show('hidden')
  page.show('visible')
  assert.equal(runs.length, 2, 'stopping removes the visibility listener')
})

test('a page that starts hidden waits until it is shown', () => {
  const page = new FakePage()
  page.visibilityState = 'hidden'
  const { runs } = supervised(page)
  assert.equal(runs.length, 0)
  page.show('visible')
  assert.equal(runs.length, 1)
})

test('a short hide within the grace period keeps the work running', () => {
  mock.timers.enable({ apis: ['setTimeout'] })
  try {
    const page = new FakePage()
    const { runs } = supervised(page, { hiddenGraceMs: 10_000 })
    page.show('hidden')
    mock.timers.tick(9_999)
    page.show('visible')
    mock.timers.tick(10_000)
    assert.equal(runs.length, 1)
    assert.equal(runs[0]!.stopped, false)
    page.show('hidden')
    mock.timers.tick(10_000)
    assert.equal(runs[0]!.stopped, true)
    page.show('visible')
    assert.equal(runs.length, 2)
  } finally {
    mock.timers.reset()
  }
})

test('coming back online restarts visible work at once', () => {
  const page = new FakePage()
  const online = new EventTarget()
  const { runs, stop } = supervised(page, { restartOnOnline: true, window: online })
  online.dispatchEvent(new Event('online'))
  assert.equal(runs.length, 2)
  assert.equal(runs[0]!.stopped, true)
  page.show('hidden')
  online.dispatchEvent(new Event('online'))
  assert.equal(runs.length, 2, 'a hidden page stays paused when the network returns')
  stop()
  online.dispatchEvent(new Event('online'))
  assert.equal(runs.length, 2)
})

test('visible-only callbacks skip hidden pages', () => {
  const page = new FakePage()
  const run = mock.fn()
  const recheck = whenPageVisible(run, page)
  recheck()
  page.visibilityState = 'hidden'
  assert.equal(pageHidden(page), true)
  recheck()
  page.visibilityState = 'visible'
  recheck()
  assert.equal(run.mock.callCount(), 2)
  assert.equal(pageHidden(), false, 'a runtime without a document is never hidden')
})
