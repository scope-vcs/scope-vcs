import type {
  RequestQueueBootstrapResponse,
  RequestQueuePageResponse,
  RequestQueueSection,
  ViewId,
} from '../../../api/types.generated'
import { replaceEqualDeep } from '../../../lib/structural-sharing'
import { createRepoResource, repoResourceKey } from '../../repo-detail/repo-resource'
import {
  appendQueuePage,
  REQUEST_QUEUE_SECTION_ORDER,
  type RequestQueuePages,
  type RequestQueueViewState,
} from './request-list-model'

type LoadRequestQueuePage = (section: RequestQueueSection, cursor: string | null, signal?: AbortSignal) => Promise<RequestQueuePageResponse>
export type RequestQueueLoaders = {
  bootstrap: (signal?: AbortSignal) => Promise<RequestQueueBootstrapResponse>
  page: LoadRequestQueuePage
}

export const requestQueueResource = createRepoResource<RequestQueueViewState>({
  name: 'requestQueue',
  invalidatedBy: ['requestList'],
  maxEntries: 12,
  maxWeight: 4 * 1024 * 1024,
  weightOf: (value) => JSON.stringify(value).length * 2,
})

export function requestQueueIdentity(scope: string, view: ViewId, search: string | null = null) {
  return repoResourceKey(scope, view, ...search === null ? [] : [search])
}

export async function refreshRequestQueue(
  key: string | null,
  loaders: RequestQueueLoaders,
  signal: AbortSignal,
): Promise<RequestQueueViewState> {
  const previous = key === null ? null : requestQueueResource.peek(key)
  const bootstrap = await loaders.bootstrap(signal)
  const entries = await Promise.all(REQUEST_QUEUE_SECTION_ORDER.map(async (section) => {
    let page = bootstrap[section]
    const depth = previous?.pages[section].requests.length ?? 0
    const cursors = new Set<string>()
    while (page.next_cursor && page.requests.length < depth && !signal.aborted) {
      if (cursors.has(page.next_cursor)) break
      cursors.add(page.next_cursor)
      page = appendQueuePage(page, await loaders.page(section, page.next_cursor, signal))
    }
    return [section, page] as const
  }))
  const latest = key === null ? null : requestQueueResource.peek(key)
  return replaceEqualDeep(latest, { pages: Object.fromEntries(entries) as RequestQueuePages })
}

export function warmRequestQueue(key: string, version: string, loaders: RequestQueueLoaders) {
  return requestQueueResource.ensure(key, version, (signal) => refreshRequestQueue(key, loaders, signal))
}

export async function loadMoreRequestQueue(key: string, section: RequestQueueSection, loaders: RequestQueueLoaders) {
  const snapshot = requestQueueResource.getSnapshot(key)
  const current = snapshot.value
  const cursor = current?.pages[section].next_cursor
  if (!current || !cursor || snapshot.pending || snapshot.stale) return
  requestQueueResource.invalidate(key)
  await requestQueueResource.ensure(key, snapshot.version ?? '', async (signal) => ({
    ...current,
    pages: {
      ...current.pages,
      [section]: appendQueuePage(current.pages[section], await loaders.page(section, cursor, signal)),
    },
  }))
}
