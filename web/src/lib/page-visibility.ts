type VisibilityDocument = EventTarget & { readonly visibilityState: DocumentVisibilityState }

export type PageVisibilityOptions = {
  document?: VisibilityDocument
  hiddenGraceMs?: number
  restartOnOnline?: boolean
  window?: EventTarget
}

export function pageHidden(target?: VisibilityDocument) {
  const page = target ?? (typeof document === 'undefined' ? undefined : document)
  return page?.visibilityState === 'hidden'
}

export function whenPageVisible(run: () => void, target?: VisibilityDocument) {
  return () => {
    if (!pageHidden(target)) run()
  }
}

export function runWhilePageVisible(
  start: () => () => void,
  {
    document: target = globalThis.document,
    hiddenGraceMs = 0,
    restartOnOnline = false,
    window: online = globalThis.window,
  }: PageVisibilityOptions = {},
) {
  let stop: (() => void) | null = null
  let pauseTimer: ReturnType<typeof setTimeout> | undefined
  const cancelPause = () => {
    clearTimeout(pauseTimer)
    pauseTimer = undefined
  }
  const pause = () => {
    cancelPause()
    stop?.()
    stop = null
  }
  const resume = () => {
    cancelPause()
    if (stop === null && !pageHidden(target)) stop = start()
  }
  const onVisibilityChange = () => {
    if (!pageHidden(target)) return resume()
    if (hiddenGraceMs <= 0) return pause()
    pauseTimer ??= setTimeout(pause, hiddenGraceMs)
  }
  const onOnline = () => {
    if (pageHidden(target)) return
    pause()
    resume()
  }
  target.addEventListener('visibilitychange', onVisibilityChange)
  if (restartOnOnline) online.addEventListener('online', onOnline)
  resume()
  return () => {
    target.removeEventListener('visibilitychange', onVisibilityChange)
    if (restartOnOnline) online.removeEventListener('online', onOnline)
    pause()
  }
}
