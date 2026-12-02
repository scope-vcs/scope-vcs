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

export type SharedRequestTab = RequestTabMetadata & {
  location: RequestTabLocation
  pinned: boolean
}

export type RequestTab = SharedRequestTab & {
  arrivedFromExternal: boolean
}

export type RequestTabsState = {
  tabs: readonly RequestTab[]
  activeId: string | null
  pinOnVisitId: string | null
}

export type RequestTabVisit = 'preview' | 'pinned' | 'arrival'

export type RequestTabClose = {
  state: RequestTabsState
  next: RequestTab | null
  focusId: string | null
  closedActive: boolean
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

export const emptyRequestTabs: RequestTabsState = { tabs: [], activeId: null, pinOnVisitId: null }

export function visitRequestTab(
  state: RequestTabsState,
  id: string | null,
  location: RequestTabLocation,
  visit: RequestTabVisit,
): RequestTabsState {
  if (id === null) {
    return state.activeId === null ? state : { ...state, activeId: null }
  }
  const pinned = visit !== 'preview' || state.pinOnVisitId === id
  const pinOnVisitId = state.pinOnVisitId === id ? null : state.pinOnVisitId
  const existing = state.tabs.find((tab) => tab.id === id)
  const tab: RequestTab = existing
    ? {
        ...existing,
        location,
        pinned: existing.pinned || pinned,
        arrivedFromExternal: false,
      }
    : {
        id,
        title: '',
        handle: id,
        stateMark: 'idle',
        location,
        pinned,
        arrivedFromExternal: false,
      }
  if (existing && state.activeId === id && pinOnVisitId === state.pinOnVisitId && sameTab(existing, tab)) {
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
  return {
    tabs: order.flatMap((openId) => byId.get(openId) ?? []),
    activeId: id,
    pinOnVisitId,
  }
}

export function pinRequestTab(state: RequestTabsState, id: string): RequestTabsState {
  if (!state.tabs.some((tab) => tab.id === id)) {
    return state.pinOnVisitId === id ? state : { ...state, pinOnVisitId: id }
  }
  return replaceTabs(state, (tab) => (tab.id !== id || tab.pinned ? tab : { ...tab, pinned: true }))
}

export function closeRequestTab(state: RequestTabsState, id: string): RequestTabClose {
  const closed = closeWorkspaceTab(workspaceTabs(state), state.activeId, id)
  const tabs = state.tabs.filter((tab) => tab.id !== id)
  const next = tabs.find((tab) => tab.id === closed.activeId) ?? null
  return {
    state: tabs.length === state.tabs.length ? state : { ...state, tabs, activeId: next?.id ?? null },
    next,
    focusId: closed.focusId,
    closedActive: state.activeId === id,
  }
}

export function refreshRequestTabs(
  state: RequestTabsState,
  metadata: readonly RequestTabMetadata[],
): RequestTabsState {
  const latest = new Map(metadata.map((entry) => [entry.id, entry]))
  return replaceTabs(state, (tab) => {
    const entry = latest.get(tab.id)
    if (
      !entry ||
      (entry.title === tab.title && entry.handle === tab.handle && entry.stateMark === tab.stateMark)
    ) {
      return tab
    }
    return { ...tab, title: entry.title, handle: entry.handle, stateMark: entry.stateMark }
  })
}

export function removeRequestTabs(
  state: RequestTabsState,
  ids: ReadonlySet<string>,
): RequestTabsState {
  const tabs = state.tabs.filter((tab) => !ids.has(tab.id))
  if (tabs.length === state.tabs.length) return state
  return {
    ...state,
    tabs,
    activeId: state.activeId !== null && ids.has(state.activeId) ? null : state.activeId,
  }
}

export function receiveRequestTabs(
  state: RequestTabsState,
  shared: readonly SharedRequestTab[],
  arrivalId: string | null,
): RequestTabsState {
  const local = new Map(state.tabs.map((tab) => [tab.id, tab]))
  const tabs = shared.map((tab) => ({
    ...tab,
    arrivedFromExternal:
      (tab.id === arrivalId && tab.id !== state.activeId) ||
      (local.get(tab.id)?.arrivedFromExternal ?? false),
  }))
  const activeId = tabs.some((tab) => tab.id === state.activeId) ? state.activeId : null
  if (
    activeId === state.activeId &&
    tabs.length === state.tabs.length &&
    tabs.every((tab, index) => {
      const current = state.tabs[index]
      return current !== undefined && sameTab(current, tab)
    })
  ) {
    return state
  }
  return { ...state, tabs, activeId }
}

export function sharedRequestTabs(state: RequestTabsState): SharedRequestTab[] {
  return state.tabs.map(({ arrivedFromExternal: _arrived, ...tab }) => tab)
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

function parseSharedRequestTab(value: unknown): SharedRequestTab | null {
  if (!isRecord(value)) return null
  const { id, title, handle, stateMark, location, pinned } = value
  if (
    typeof id !== 'string' ||
    !id ||
    typeof title !== 'string' ||
    typeof handle !== 'string' ||
    typeof stateMark !== 'string' ||
    !STATE_MARKS.has(stateMark) ||
    typeof pinned !== 'boolean' ||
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
  }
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

function sameTab(left: RequestTab, right: RequestTab) {
  return (
    left.id === right.id &&
    left.title === right.title &&
    left.handle === right.handle &&
    left.stateMark === right.stateMark &&
    left.pinned === right.pinned &&
    left.arrivedFromExternal === right.arrivedFromExternal &&
    sameLocation(left.location, right.location)
  )
}

function sameLocation(left: RequestTabLocation, right: RequestTabLocation) {
  return (
    left.pathname === right.pathname &&
    left.hash === right.hash &&
    JSON.stringify(left.search) === JSON.stringify(right.search)
  )
}
