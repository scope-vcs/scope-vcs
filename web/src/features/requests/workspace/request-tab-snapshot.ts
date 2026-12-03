import type { RequestStateMark } from '../detail/request-labels'

const MAX_CLOSED_TOMBSTONES = 64

export type RequestTabLocation = {
  pathname: string
  search: Record<string, unknown>
  hash: string
}

export type RequestTabMetadata = {
  id: string
  title: string
  handle: string
  stateMark: RequestStateMark
}

export type RequestTabPreviewVersion = {
  id: string
  openedAt: number
}

export type SharedRequestTab = RequestTabMetadata & {
  location: RequestTabLocation
  pinned: boolean
  openedAt: number
  position: number
  locationUpdatedAt: number
  metadataUpdatedAt: number
}

export type SharedRequestTabsSnapshot = {
  tabs: SharedRequestTab[]
  closedAt: Record<string, number>
  latestPreview: RequestTabPreviewVersion | null
}

const STATE_MARKS: ReadonlySet<string> = new Set<RequestStateMark>([
  'merged',
  'closed',
  'ask',
  'ready',
  'failed',
  'attention',
  'waiting',
  'idle',
])

export function parseSharedRequestTabsSnapshot(value: unknown): SharedRequestTabsSnapshot | null {
  if (!isRecord(value) || !('tabs' in value)) return null
  return {
    tabs: parseSharedRequestTabs(value.tabs),
    closedAt: parseClosedAt('closedAt' in value ? value.closedAt : undefined),
    latestPreview: parsePreviewVersion('latestPreview' in value ? value.latestPreview : undefined),
  }
}

export function parseSharedRequestTabs(value: unknown): SharedRequestTab[] {
  if (!Array.isArray(value)) return []
  const seen = new Set<string>()
  return value.flatMap((entry: unknown) => {
    const tab = parseSharedRequestTab(entry)
    if (!tab || seen.has(tab.id)) return []
    seen.add(tab.id)
    return [tab]
  })
}

export function sameSharedRequestTabsSnapshot(
  left: SharedRequestTabsSnapshot,
  right: SharedRequestTabsSnapshot,
) {
  return (
    sameClosedAt(left.closedAt, right.closedAt) &&
    samePreviewVersion(left.latestPreview, right.latestPreview) &&
    left.tabs.length === right.tabs.length &&
    left.tabs.every((tab, index) => {
      const other = right.tabs[index]
      return other !== undefined && sameTab(tab, other)
    })
  )
}

export function sameTab(left: SharedRequestTab, right: SharedRequestTab) {
  return (
    left.id === right.id &&
    left.title === right.title &&
    left.handle === right.handle &&
    left.stateMark === right.stateMark &&
    left.pinned === right.pinned &&
    left.openedAt === right.openedAt &&
    left.position === right.position &&
    left.locationUpdatedAt === right.locationUpdatedAt &&
    left.metadataUpdatedAt === right.metadataUpdatedAt &&
    sameLocation(left.location, right.location) &&
    (!('arrivedFromExternal' in left) ||
      !('arrivedFromExternal' in right) ||
      left.arrivedFromExternal === right.arrivedFromExternal)
  )
}

export function sameLocation(left: RequestTabLocation, right: RequestTabLocation) {
  return locationOrderKey(left) === locationOrderKey(right)
}

export function samePreviewVersion(
  left: RequestTabPreviewVersion | null,
  right: RequestTabPreviewVersion | null,
) {
  if (left === right) return true
  if (!left || !right) return false
  return left.id === right.id && left.openedAt === right.openedAt
}

export function sameClosedAt(
  left: Readonly<Record<string, number>>,
  right: Readonly<Record<string, number>>,
) {
  const leftKeys = Object.keys(left)
  const rightKeys = Object.keys(right)
  if (leftKeys.length !== rightKeys.length) return false
  return leftKeys.every((key) => left[key] === right[key])
}

export function locationOrderKey(location: RequestTabLocation) {
  return JSON.stringify([location.pathname, location.hash, canonicalizeValue(location.search)])
}

export function metadataOrderKey(tab: Pick<SharedRequestTab, 'title' | 'handle' | 'stateMark'>) {
  return JSON.stringify([tab.title, tab.handle, tab.stateMark])
}

export function boundClosedAt(closedAt: Record<string, number>) {
  const entries = Object.entries(closedAt)
  if (entries.length <= MAX_CLOSED_TOMBSTONES) return closedAt
  entries.sort((a, b) => b[1] - a[1])
  return Object.fromEntries(entries.slice(0, MAX_CLOSED_TOMBSTONES))
}

function canonicalizeValue(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(canonicalizeValue)
  if (isRecord(value)) {
    return Object.fromEntries(
      Object.keys(value)
        .sort()
        .map((key) => [key, canonicalizeValue(value[key])]),
    )
  }
  return value
}

function parseSharedRequestTab(value: unknown): SharedRequestTab | null {
  if (!isRecord(value)) return null
  const {
    id,
    title,
    handle,
    stateMark,
    location,
    pinned,
    openedAt,
    position,
    locationUpdatedAt,
    metadataUpdatedAt,
  } = value
  if (
    typeof id !== 'string' ||
    !id ||
    typeof title !== 'string' ||
    typeof handle !== 'string' ||
    typeof stateMark !== 'string' ||
    !STATE_MARKS.has(stateMark) ||
    typeof pinned !== 'boolean' ||
    typeof openedAt !== 'number' ||
    !Number.isFinite(openedAt) ||
    openedAt <= 0 ||
    typeof position !== 'number' ||
    !Number.isFinite(position) ||
    position <= 0 ||
    typeof locationUpdatedAt !== 'number' ||
    !Number.isFinite(locationUpdatedAt) ||
    locationUpdatedAt <= 0 ||
    typeof metadataUpdatedAt !== 'number' ||
    !Number.isFinite(metadataUpdatedAt) ||
    metadataUpdatedAt < 0 ||
    !isRecord(location) ||
    typeof location.pathname !== 'string' ||
    typeof location.hash !== 'string' ||
    !isRecord(location.search)
  ) {
    return null
  }
  return {
    id,
    title,
    handle,
    stateMark: stateMark as RequestStateMark,
    location: { pathname: location.pathname, search: location.search, hash: location.hash },
    pinned,
    openedAt,
    position,
    locationUpdatedAt,
    metadataUpdatedAt,
  }
}

function parsePreviewVersion(value: unknown): RequestTabPreviewVersion | null {
  if (!isRecord(value)) return null
  const { id, openedAt } = value
  if (typeof id !== 'string' || !id || typeof openedAt !== 'number' || !Number.isFinite(openedAt) || openedAt <= 0) {
    return null
  }
  return { id, openedAt }
}

function parseClosedAt(value: unknown): Record<string, number> {
  if (!isRecord(value)) return {}
  const parsed: Record<string, number> = {}
  for (const [id, timestamp] of Object.entries(value)) {
    if (id && typeof timestamp === 'number' && Number.isFinite(timestamp) && timestamp > 0) {
      parsed[id] = timestamp
    }
  }
  return boundClosedAt(parsed)
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}
