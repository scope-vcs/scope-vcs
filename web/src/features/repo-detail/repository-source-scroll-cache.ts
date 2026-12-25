import { createBoundedCache } from '../../lib/bounded-cache'
import { perPage } from '../../lib/page-state'

const sourceScrollPositions = perPage(() => createBoundedCache<string, number>({ maxEntries: 64 }))

export function readRepositorySourceScroll(key: string | null) {
  if (!key) return 0
  return sourceScrollPositions().peek(key) ?? 0
}

export function writeRepositorySourceScroll(key: string | null, scrollTop: number) {
  if (!key) return
  sourceScrollPositions().set(key, scrollTop)
}
