const QUIET_MS = 500

export function savesData() {
  return (navigator as Navigator & { connection?: { saveData?: boolean } }).connection?.saveData === true
}

export function whenIdle(run: () => void) {
  if (typeof window.requestIdleCallback === 'function') window.requestIdleCallback(run)
  else setTimeout(run)
}

export function whenPageSettles(run: () => void) {
  let stopped = false
  let timer: ReturnType<typeof setTimeout> | undefined
  const waitForQuiet = () => {
    clearTimeout(timer)
    timer = setTimeout(() => whenIdle(() => {
      if (stopped || scriptsLoading()) return
      stop()
      run()
    }), QUIET_MS)
  }
  const finished = new PerformanceObserver(waitForQuiet)
  const stop = () => {
    stopped = true
    clearTimeout(timer)
    finished.disconnect()
  }
  finished.observe({ type: 'resource' })
  waitForQuiet()
  return stop
}

function scriptsLoading() {
  return Array.from(document.scripts).some(({ src }) => src && performance.getEntriesByName(src).length === 0)
}
