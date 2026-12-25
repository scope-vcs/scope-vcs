import { perPage } from './page-state'

const resets = new Set<() => void>()

export function onViewerChange(reset: () => void) {
  resets.add(reset)
}

export function resetViewerState() {
  for (const reset of resets) reset()
}

type Viewer = {
  id: string | null | undefined
  sessionReady: boolean
  sessionWaiters: Set<() => void>
  waiters: Set<(viewerId: string | null) => void>
}

const viewer = perPage((): Viewer => ({
  id: undefined,
  sessionReady: false,
  sessionWaiters: new Set(),
  waiters: new Set(),
}))

export function getCurrentViewerId() {
  return viewer().id
}

export function whenViewerActive(boundMs: number): Promise<string | null | undefined> {
  const { id, waiters } = viewer()
  if (id !== undefined) return Promise.resolve(id)
  return new Promise((resolve) => {
    const wake = (activeViewerId?: string | null) => {
      clearTimeout(timer)
      waiters.delete(wake)
      resolve(activeViewerId)
    }
    const timer = setTimeout(wake, boundMs)
    waiters.add(wake)
  })
}

export function activateViewer(viewerId: string | null) {
  const page = viewer()
  const previous = page.id
  page.id = viewerId
  if (previous !== undefined && previous !== viewerId) resetViewerState()
  for (const wake of page.waiters) wake(viewerId)
  return previous
}

export function sessionReady() {
  return viewer().sessionReady
}

export function markSessionReady() {
  const page = viewer()
  page.sessionReady = true
  for (const wake of page.sessionWaiters) wake()
}

export function whenSessionReady(boundMs: number) {
  const page = viewer()
  if (page.sessionReady) return Promise.resolve()
  return new Promise<void>((resolve) => {
    const wake = () => {
      clearTimeout(timer)
      page.sessionWaiters.delete(wake)
      resolve()
    }
    const timer = setTimeout(wake, boundMs)
    page.sessionWaiters.add(wake)
  })
}
