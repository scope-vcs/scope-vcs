import assert from 'node:assert/strict'
import test from 'node:test'
import { runWhilePageVisible } from './page-visibility'
import { FakePage } from './page-visibility-test-fixtures'
import { createUnixClock } from './use-unix-clock'

test('the clock stops ticking while hidden and publishes the current time when shown', () => {
  const page = new FakePage()
  let nowMs = 1_000_000
  const timers = new Set<() => void>()
  const clock = createUnixClock({
    every: (tick) => {
      timers.add(tick)
      return () => timers.delete(tick)
    },
    now: () => nowMs,
    whileVisible: (start) => runWhilePageVisible(start, { document: page }),
  })
  const tickAll = () => { for (const tick of timers) tick() }
  let notified = 0
  const unsubscribe = clock.subscribe(() => { notified += 1 })
  assert.equal(timers.size, 1)

  nowMs += 15_000
  tickAll()
  assert.equal(clock.snapshot(), 1_015)
  assert.equal(notified, 1)

  page.show('hidden')
  assert.equal(timers.size, 0, 'a hidden page holds no interval')
  nowMs += 600_000
  tickAll()
  assert.equal(clock.snapshot(), 1_015)

  page.show('visible')
  assert.equal(clock.snapshot(), 1_615, 'returning publishes the current time immediately')
  assert.equal(notified, 2)
  assert.equal(timers.size, 1)

  unsubscribe()
  assert.equal(timers.size, 0)
  page.show('hidden')
  page.show('visible')
  assert.equal(timers.size, 0, 'an unsubscribed clock stays stopped')
})

test('subscribers share one interval', () => {
  const page = new FakePage()
  let intervals = 0
  const clock = createUnixClock({
    every: () => {
      intervals += 1
      return () => { intervals -= 1 }
    },
    whileVisible: (start) => runWhilePageVisible(start, { document: page }),
  })
  const first = clock.subscribe(() => {})
  const second = clock.subscribe(() => {})
  assert.equal(intervals, 1)
  first()
  assert.equal(intervals, 1)
  second()
  assert.equal(intervals, 0)
})
