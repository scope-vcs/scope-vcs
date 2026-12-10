import { useSyncExternalStore } from 'react'
import { runWhilePageVisible } from './page-visibility'

const TICK_MS = 15_000

type UnixClockOptions = {
  every?: (tick: () => void, milliseconds: number) => () => void
  now?: () => number
  whileVisible?: (start: () => () => void) => () => void
}

export function createUnixClock({
  every = (tick, milliseconds) => {
    const timer = setInterval(tick, milliseconds)
    return () => clearInterval(timer)
  },
  now = Date.now,
  whileVisible = runWhilePageVisible,
}: UnixClockOptions = {}) {
  const listeners = new Set<() => void>()
  let stop: (() => void) | null = null
  let nowUnix = unixFrom(now())
  let readAtMs = now()

  function tick() {
    const next = unixFrom(now())
    if (next === nowUnix) return
    nowUnix = next
    readAtMs = now()
    for (const listener of listeners) listener()
  }

  function subscribe(listener: () => void) {
    stop ??= whileVisible(() => {
      tick()
      return every(tick, TICK_MS)
    })
    listeners.add(listener)
    return () => {
      listeners.delete(listener)
      if (listeners.size > 0 || stop === null) return
      stop()
      stop = null
    }
  }

  function snapshot() {
    return nowUnix
  }

  function serverSnapshot() {
    if (now() - readAtMs >= 1_000) {
      nowUnix = unixFrom(now())
      readAtMs = now()
    }
    return nowUnix
  }

  return { serverSnapshot, snapshot, subscribe }
}

function unixFrom(milliseconds: number) {
  return Math.floor(milliseconds / 1_000)
}

const clock = createUnixClock()

export function useUnixClock() {
  return useSyncExternalStore(clock.subscribe, clock.snapshot, clock.serverSnapshot)
}
