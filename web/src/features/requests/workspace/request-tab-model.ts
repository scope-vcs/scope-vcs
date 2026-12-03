import {
  closeWorkspaceTab,
  openWorkspaceTab,
} from '../../../components/workspace-tab-model'
import type {
  RequestBacklogItemResponse,
  RequestListItemResponse,
  RequestSummaryResponse,
} from '../../../api/types.generated'
import { requestStateMark, type RequestStateMark } from '../detail/request-labels'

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

export type RequestTab = SharedRequestTab & {
  arrivedFromExternal: boolean
}

export type RequestTabsState = {
  tabs: readonly RequestTab[]
  closedAt: Readonly<Record<string, number>>
  latestPreview: RequestTabPreviewVersion | null
  activeId: string | null
  pinOnVisitId: string | null
  unavailableIds: ReadonlySet<string>
  pendingMetadata: ReadonlyMap<string, RequestTabMetadata>
}

export type RequestTabVisit = 'preview' | 'pinned' | 'arrival'

export type RequestTabClose = {
  state: RequestTabsState
  next: RequestTab | null
  focusId: string | null
  closedActive: boolean
}

export type RequestTabMerge = {
  state: RequestTabsState
  changed: boolean
  needsRepublish: boolean
  closedActive: boolean
  nextAfterClose: RequestTab | null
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

export const emptyRequestTabs: RequestTabsState = {
  tabs: [],
  closedAt: {},
  latestPreview: null,
  activeId: null,
  pinOnVisitId: null,
  unavailableIds: new Set(),
  pendingMetadata: new Map(),
}

export function visitRequestTab(
  state: RequestTabsState,
  id: string | null,
  location: RequestTabLocation,
  visit: RequestTabVisit,
  now = nextTimestamp(state),
): RequestTabsState {
  if (id === null) {
    return state.activeId === null ? state : { ...state, activeId: null }
  }
  if (state.unavailableIds.has(id)) {
    return state.activeId === id ? { ...state, activeId: null } : state
  }
  const pinned = visit !== 'preview' || state.pinOnVisitId === id
  const pinOnVisitId = state.pinOnVisitId === id ? null : state.pinOnVisitId
  const existing = state.tabs.find((tab) => tab.id === id)
  const locationChanged = !existing || !sameLocation(existing.location, location)
  const locationUpdatedAt = locationChanged ? nextTimestamp(state, now) : existing.locationUpdatedAt
  const replacedPreview =
    !existing && !pinned ? [...state.tabs].reverse().find((current) => !current.pinned) : undefined
  const openedAt = existing?.openedAt ?? locationUpdatedAt
  const position = existing?.position ?? replacedPreview?.position ?? openedAt
  const pending = existing ? undefined : state.pendingMetadata.get(id)
  const pendingMetadata = pending
    ? withoutKey(state.pendingMetadata, id)
    : state.pendingMetadata
  const latestPreview =
    existing || pinned
      ? state.latestPreview
      : pickLatestPreview(state.latestPreview, { id, openedAt })
  const tab: RequestTab = existing
    ? {
        ...existing,
        location,
        pinned: existing.pinned || pinned,
        arrivedFromExternal: false,
        locationUpdatedAt,
      }
    : {
        id,
        title: pending?.title ?? '',
        handle: pending?.handle ?? id,
        stateMark: pending?.stateMark ?? 'idle',
        location,
        pinned,
        arrivedFromExternal: false,
        openedAt,
        position,
        locationUpdatedAt,
        metadataUpdatedAt: pending ? openedAt : 0,
      }
  if (
    existing &&
    state.activeId === id &&
    pinOnVisitId === state.pinOnVisitId &&
    sameTab(existing, tab)
  ) {
    return state
  }
  const ids = state.tabs.map((current) => current.id)
  const order = existing
    ? ids
    : pinned
      ? [...ids, id]
      : openWorkspaceTab(workspaceTabs(state), id, false).openIds
  const byId = new Map(state.tabs.map((current) => [current.id, current]))
  byId.set(id, tab)
  const tabs = order.flatMap((openId) => byId.get(openId) ?? [])
  return {
    ...state,
    tabs,
    latestPreview,
    activeId: id,
    pinOnVisitId,
    pendingMetadata,
  }
}

export function pinRequestTab(
  state: RequestTabsState,
  id: string,
): RequestTabsState {
  if (!state.tabs.some((tab) => tab.id === id)) {
    return state.pinOnVisitId === id ? state : { ...state, pinOnVisitId: id }
  }
  return replaceTabs(state, (tab) => (tab.id !== id || tab.pinned ? tab : { ...tab, pinned: true }))
}

export function closeRequestTab(
  state: RequestTabsState,
  id: string,
  now = nextTimestamp(state),
): RequestTabClose {
  const closed = closeWorkspaceTab(workspaceTabs(state), state.activeId, id)
  const tabs = state.tabs.filter((tab) => tab.id !== id)
  const next = tabs.find((tab) => tab.id === closed.activeId) ?? null
  if (tabs.length === state.tabs.length) {
    return { state, next, focusId: closed.focusId, closedActive: state.activeId === id }
  }
  const closedAt = recordClosed(state.closedAt, [id], nextTimestamp(state, now))
  return {
    state: { ...state, tabs, closedAt, activeId: next?.id ?? null },
    next,
    focusId: closed.focusId,
    closedActive: state.activeId === id,
  }
}

export function refreshRequestTabs(
  state: RequestTabsState,
  metadata: readonly RequestTabMetadata[],
  {
    fillMissingOnly = false,
    rememberMissing = false,
    now = nextTimestamp(state),
  }: { fillMissingOnly?: boolean; rememberMissing?: boolean; now?: number } = {},
): RequestTabsState {
  const latest = new Map(metadata.map((entry) => [entry.id, entry]))
  const metadataUpdatedAt = nextTimestamp(state, now)
  let unavailableIds: Set<string> | null = null
  let pendingMetadata: Map<string, RequestTabMetadata> | null = null
  const openIds = new Set(state.tabs.map((tab) => tab.id))
  for (const entry of metadata) {
    if (state.unavailableIds.has(entry.id)) {
      unavailableIds ??= new Set(state.unavailableIds)
      unavailableIds.delete(entry.id)
    }
    if (rememberMissing && !openIds.has(entry.id)) {
      const existingPending = state.pendingMetadata.get(entry.id)
      if (
        !existingPending ||
        existingPending.title !== entry.title ||
        existingPending.handle !== entry.handle ||
        existingPending.stateMark !== entry.stateMark
      ) {
        pendingMetadata ??= new Map(state.pendingMetadata)
        pendingMetadata.set(entry.id, entry)
      }
    }
  }
  const next = replaceTabs(state, (tab) => {
    const entry = latest.get(tab.id)
    if (!entry) return tab
    if (fillMissingOnly && tab.title !== '') return tab
    if (
      tab.metadataUpdatedAt > 0 &&
      entry.title === tab.title &&
      entry.handle === tab.handle &&
      entry.stateMark === tab.stateMark
    ) {
      return tab
    }
    return {
      ...tab,
      title: entry.title,
      handle: entry.handle,
      stateMark: entry.stateMark,
      metadataUpdatedAt,
    }
  })
  if (!unavailableIds && !pendingMetadata) return next
  return {
    ...next,
    unavailableIds: unavailableIds ?? next.unavailableIds,
    pendingMetadata: pendingMetadata ?? next.pendingMetadata,
  }
}

export function markRequestTabUnavailable(
  state: RequestTabsState,
  id: string,
  now = nextTimestamp(state),
): RequestTabsState {
  const alreadyUnavailable = state.unavailableIds.has(id)
  const hasTab = state.tabs.some((tab) => tab.id === id)
  const hasPending = state.pendingMetadata.has(id)
  const closed = state.closedAt[id] ?? 0
  if (alreadyUnavailable && !hasTab && !hasPending && state.activeId !== id && closed > 0) {
    return state
  }
  const unavailableIds = alreadyUnavailable ? state.unavailableIds : new Set([...state.unavailableIds, id])
  const pendingMetadata = hasPending ? withoutKey(state.pendingMetadata, id) : state.pendingMetadata
  const tabs = hasTab ? state.tabs.filter((tab) => tab.id !== id) : state.tabs
  const closedAt =
    hasTab || closed === 0 ? recordClosed(state.closedAt, [id], nextTimestamp(state, now)) : state.closedAt
  return {
    ...state,
    tabs,
    closedAt,
    unavailableIds,
    pendingMetadata,
    activeId: state.activeId === id ? null : state.activeId,
  }
}

export function removeRequestTabs(
  state: RequestTabsState,
  ids: ReadonlySet<string>,
  now = nextTimestamp(state),
): RequestTabsState {
  const removed = state.tabs.filter((tab) => ids.has(tab.id)).map((tab) => tab.id)
  if (removed.length === 0) return state
  const tabs = state.tabs.filter((tab) => !ids.has(tab.id))
  const closedAt = recordClosed(state.closedAt, removed, nextTimestamp(state, now))
  return {
    ...state,
    tabs,
    closedAt,
    activeId: state.activeId !== null && ids.has(state.activeId) ? null : state.activeId,
  }
}

export function mergeSharedRequestTabs(
  state: RequestTabsState,
  incoming: SharedRequestTabsSnapshot,
  arrivalId: string | null,
): RequestTabMerge {
  let closedAt = mergeClosedAt(state.closedAt, incoming.closedAt)
  let latestPreview = pickLatestPreview(state.latestPreview, incoming.latestPreview)
  for (const tab of state.tabs) {
    if (!tab.pinned) latestPreview = pickLatestPreview(latestPreview, { id: tab.id, openedAt: tab.openedAt })
  }
  for (const tab of incoming.tabs) {
    if (!tab.pinned) latestPreview = pickLatestPreview(latestPreview, { id: tab.id, openedAt: tab.openedAt })
  }

  const localById = new Map(state.tabs.map((tab) => [tab.id, tab]))
  const incomingById = new Map(incoming.tabs.map((tab) => [tab.id, tab]))
  const orderedIds = state.tabs.map((tab) => tab.id)
  for (const tab of incoming.tabs) {
    if (!localById.has(tab.id)) orderedIds.push(tab.id)
  }

  const candidates: RequestTab[] = []
  for (const id of orderedIds) {
    const local = localById.get(id)
    const remote = incomingById.get(id)
    if (state.unavailableIds.has(id)) {
      const blockedAt = Math.max(local?.openedAt ?? 0, remote?.openedAt ?? 0)
      if (blockedAt > 0 && blockedAt >= (closedAt[id] ?? 0)) {
        closedAt = recordClosed(closedAt, [id], blockedAt)
      }
      continue
    }
    const closed = closedAt[id] ?? 0
    const liveLocal = local && local.openedAt > closed ? local : undefined
    const liveRemote = remote && remote.openedAt > closed ? remote : undefined
    const picked = mergeTab(liveLocal, liveRemote)
    if (!picked) continue
    if (!picked.pinned && latestPreview && (picked.id !== latestPreview.id || picked.openedAt !== latestPreview.openedAt)) {
      continue
    }
    candidates.push({
      ...picked,
      arrivedFromExternal:
        (id === arrivalId && id !== state.activeId) ||
        (liveLocal?.arrivedFromExternal ?? false),
    })
  }

  const tabs = candidates.sort(
    (left, right) => left.position - right.position || left.id.localeCompare(right.id),
  )

  const localActive = state.activeId !== null ? localById.get(state.activeId) : undefined
  const activePresent = state.activeId !== null && tabs.some((tab) => tab.id === state.activeId)
  const activeClosed =
    !activePresent &&
    localActive !== undefined &&
    ((closedAt[localActive.id] ?? 0) >= localActive.openedAt || state.unavailableIds.has(localActive.id))

  let nextAfterClose: RequestTab | null = null
  let activeId = state.activeId
  if (activeClosed && state.activeId !== null) {
    const oldIndex = state.tabs.findIndex((tab) => tab.id === state.activeId)
    nextAfterClose = tabs[Math.min(Math.max(oldIndex, 0), tabs.length - 1)] ?? null
    activeId = nextAfterClose?.id ?? null
  } else if (!activePresent) {
    activeId = null
  }

  const sameTabs =
    tabs.length === state.tabs.length &&
    tabs.every((tab, index) => {
      const current = state.tabs[index]
      return current !== undefined && sameTab(current, tab)
    })
  const sameClosed = sameClosedAt(state.closedAt, closedAt)
  const samePreview = samePreviewVersion(state.latestPreview, latestPreview)
  const changed = !(sameTabs && sameClosed && samePreview && activeId === state.activeId)
  const nextState = changed ? { ...state, tabs, closedAt, latestPreview, activeId } : state
  const mergedShared = sharedRequestTabsSnapshot(nextState)
  const needsRepublish = !sameSharedRequestTabsSnapshot(mergedShared, incoming)
  return {
    state: nextState,
    changed,
    needsRepublish,
    closedActive: activeClosed,
    nextAfterClose,
  }
}

export function sharedRequestTabsSnapshot(state: RequestTabsState): SharedRequestTabsSnapshot {
  return {
    tabs: state.tabs.map(({ arrivedFromExternal: _arrived, ...tab }) => tab),
    closedAt: { ...state.closedAt },
    latestPreview: state.latestPreview ? { ...state.latestPreview } : null,
  }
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

export function requestTabIdFromPath(requestsPath: string, pathname: string) {
  if (!pathname.startsWith(`${requestsPath}/`)) return null
  const segment = pathname.slice(requestsPath.length + 1).split('/')[0]
  if (!segment) return null
  try {
    return decodeURIComponent(segment)
  } catch {
    return segment
  }
}

export function requestTabMetadata(
  request: RequestListItemResponse | RequestSummaryResponse,
): RequestTabMetadata {
  return {
    id: request.id,
    title: request.title,
    handle: request.handle,
    stateMark: requestStateMark(request),
  }
}

export function requestAskTabMetadata(item: RequestBacklogItemResponse): RequestTabMetadata {
  return {
    id: item.id,
    title: item.title,
    handle: item.handle,
    stateMark: item.worker ? 'idle' : 'ask',
  }
}

export function requestTabShowsChanges(tab: Pick<RequestTab, 'location'>) {
  return /\/changes\/?$/.test(tab.location.pathname)
}

export function requestTabForShortcut(tabs: readonly RequestTab[], code: string) {
  const digit = /^Digit([1-9])$/.exec(code)?.[1]
  return digit ? tabs[Number(digit) - 1] ?? null : null
}

export function requestTabLabel(tab: Pick<RequestTab, 'title' | 'handle'>) {
  return tab.title || tab.handle
}

function nextTimestamp(state: RequestTabsState, now = Date.now()) {
  let latest = state.latestPreview?.openedAt ?? 0
  for (const tab of state.tabs) {
    if (tab.openedAt > latest) latest = tab.openedAt
    if (tab.locationUpdatedAt > latest) latest = tab.locationUpdatedAt
    if (tab.metadataUpdatedAt > latest) latest = tab.metadataUpdatedAt
  }
  for (const timestamp of Object.values(state.closedAt)) {
    if (timestamp > latest) latest = timestamp
  }
  return Math.max(now, latest + 1)
}

function recordClosed(
  existing: Readonly<Record<string, number>>,
  ids: readonly string[],
  timestamp: number,
) {
  const merged: Record<string, number> = { ...existing }
  for (const id of ids) {
    merged[id] = Math.max(merged[id] ?? 0, timestamp)
  }
  return boundClosedAt(merged)
}

function mergeClosedAt(
  left: Readonly<Record<string, number>>,
  right: Readonly<Record<string, number>>,
) {
  const merged: Record<string, number> = { ...left }
  for (const [id, timestamp] of Object.entries(right)) {
    merged[id] = Math.max(merged[id] ?? 0, timestamp)
  }
  return boundClosedAt(merged)
}

function boundClosedAt(closedAt: Record<string, number>) {
  const entries = Object.entries(closedAt)
  if (entries.length <= MAX_CLOSED_TOMBSTONES) return closedAt
  entries.sort((a, b) => b[1] - a[1])
  return Object.fromEntries(entries.slice(0, MAX_CLOSED_TOMBSTONES))
}

function pickLatestPreview(
  left: RequestTabPreviewVersion | null,
  right: RequestTabPreviewVersion | null,
): RequestTabPreviewVersion | null {
  if (!left) return right
  if (!right) return left
  if (right.openedAt > left.openedAt) return right
  if (left.openedAt > right.openedAt) return left
  return right.id > left.id ? right : left
}

function mergeTab(local: RequestTab | undefined, remote: SharedRequestTab | undefined): SharedRequestTab | undefined {
  if (!local) return remote
  if (!remote) return local
  const locationWinner = pickLocationWinner(local, remote)
  const metadataWinner = pickMetadataWinner(local, remote)
  return {
    id: local.id,
    title: metadataWinner.title,
    handle: metadataWinner.handle,
    stateMark: metadataWinner.stateMark,
    location: locationWinner.location,
    pinned: local.pinned || remote.pinned,
    openedAt: Math.max(local.openedAt, remote.openedAt),
    position: Math.min(local.position, remote.position),
    locationUpdatedAt: locationWinner.locationUpdatedAt,
    metadataUpdatedAt: metadataWinner.metadataUpdatedAt,
  }
}

function pickLocationWinner(local: SharedRequestTab, remote: SharedRequestTab) {
  if (remote.locationUpdatedAt > local.locationUpdatedAt) return remote
  if (local.locationUpdatedAt > remote.locationUpdatedAt) return local
  return locationOrderKey(remote.location) > locationOrderKey(local.location) ? remote : local
}

function pickMetadataWinner(local: SharedRequestTab, remote: SharedRequestTab) {
  if (remote.metadataUpdatedAt > local.metadataUpdatedAt) return remote
  if (local.metadataUpdatedAt > remote.metadataUpdatedAt) return local
  if (remote.title !== '' && local.title === '') return remote
  if (local.title !== '' && remote.title === '') return local
  return metadataOrderKey(remote) > metadataOrderKey(local) ? remote : local
}

function locationOrderKey(location: RequestTabLocation) {
  return JSON.stringify([location.pathname, location.hash, canonicalizeValue(location.search)])
}

function metadataOrderKey(tab: Pick<SharedRequestTab, 'title' | 'handle' | 'stateMark'>) {
  return JSON.stringify([tab.title, tab.handle, tab.stateMark])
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

function withoutKey<K, V>(map: ReadonlyMap<K, V>, key: K) {
  const next = new Map(map)
  next.delete(key)
  return next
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

function workspaceTabs(state: RequestTabsState) {
  return {
    openIds: state.tabs.map((tab) => tab.id),
    previewId: [...state.tabs].reverse().find((tab) => !tab.pinned)?.id ?? null,
  }
}

function replaceTabs(
  state: RequestTabsState,
  replace: (tab: RequestTab) => RequestTab,
): RequestTabsState {
  const tabs = state.tabs.map(replace)
  return tabs.some((tab, index) => tab !== state.tabs[index]) ? { ...state, tabs } : state
}

function sameTab(left: SharedRequestTab, right: SharedRequestTab) {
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

function sameLocation(left: RequestTabLocation, right: RequestTabLocation) {
  return locationOrderKey(left) === locationOrderKey(right)
}

function samePreviewVersion(
  left: RequestTabPreviewVersion | null,
  right: RequestTabPreviewVersion | null,
) {
  if (left === right) return true
  if (!left || !right) return false
  return left.id === right.id && left.openedAt === right.openedAt
}

function sameClosedAt(
  left: Readonly<Record<string, number>>,
  right: Readonly<Record<string, number>>,
) {
  const leftKeys = Object.keys(left)
  const rightKeys = Object.keys(right)
  if (leftKeys.length !== rightKeys.length) return false
  return leftKeys.every((key) => left[key] === right[key])
}
