import { createRepoResource, repoResourceKey, repoTimelineGeneration } from '../../repo-detail/repo-resource'
import { perPage } from '../../../lib/page-state'
import { resourceErrorMessage } from '../../../lib/use-cached-resource'
import { collectionFromPage, mergeRefreshedDiscussionPage, type DiscussionCollection } from './request-discussion-model'
import type { RequestDiscussionPage } from './request-discussion-types'

export type RequestDiscussionState = {
  collection: DiscussionCollection
  epoch: number
  error: string | null
  loadedVersion: number
  loadingMore: boolean
  projectedPush: string | null
  scrollTop: number
  threadHeights: ReadonlyMap<string, number>
}

const DISCUSSION_PAGE_MAX = 100
const FRESH_DISCUSSION_MS = 10_000

type LoadProjectionPage = (input: { cursor?: string; limit: number }) => Promise<RequestDiscussionPage>

const discussions = perPage(() => ({
  epochs: 0,
  freshLoads: new Map<number, { loadedAtMs: number; timeline: number }>(),
  projectionRequests: new Map<string, { epoch: number; push: string }>(),
}))

export const requestDiscussionResource = createRepoResource<RequestDiscussionState>({
  name: 'requestDiscussion',
  invalidatedBy: [],
  maxEntries: 8,
  maxWeight: 8 * 500,
  weightOf: ({ collection }) => collection.order.length,
  onHandedOver: ({ epoch }) => {
    const page = discussions()
    page.epochs = Math.max(page.epochs, epoch)
    markRequestDiscussionFresh(epoch)
  },
})

export function requestDiscussionCacheKey({ repoId, requestId, viewerId }: {
  repoId: string
  requestId: string
  viewerId: string
}) {
  return repoResourceKey(repoId, viewerId, requestId)
}

function requestDiscussionState(page: RequestDiscussionPage): RequestDiscussionState {
  return {
    collection: collectionFromPage(page),
    epoch: discussions().epochs += 1,
    error: null,
    loadedVersion: page.snapshot_version,
    loadingMore: false,
    projectedPush: null,
    scrollTop: 0,
    threadHeights: new Map(),
  }
}

export async function loadRequestDiscussionState(
  load: () => Promise<RequestDiscussionPage | null>,
  now: () => number = Date.now,
) {
  const timeline = repoTimelineGeneration()
  const page = await load()
  if (!page) throw new Error('Discussion is unavailable.')
  const state = requestDiscussionState(page)
  rememberFresh(state.epoch, timeline, now())
  return state
}

function rememberFresh(epoch: number, timeline: number, loadedAtMs: number) {
  const { freshLoads } = discussions()
  for (const [retained, fresh] of freshLoads) {
    if (loadedAtMs - fresh.loadedAtMs >= FRESH_DISCUSSION_MS) freshLoads.delete(retained)
  }
  freshLoads.set(epoch, { loadedAtMs, timeline })
}

export function markRequestDiscussionFresh(epoch: number, now = Date.now()) {
  rememberFresh(epoch, repoTimelineGeneration(), now)
}

export function consumeFreshRequestDiscussion(epoch: number, now = Date.now()) {
  const { freshLoads } = discussions()
  const fresh = freshLoads.get(epoch)
  freshLoads.delete(epoch)
  return fresh !== undefined &&
    fresh.timeline === repoTimelineGeneration() &&
    now - fresh.loadedAtMs < FRESH_DISCUSSION_MS
}

export function updateRequestDiscussion(
  key: string,
  epoch: number,
  patch: Partial<Omit<RequestDiscussionState, 'epoch'>>,
) {
  const current = requestDiscussionResource.peek(key)
  if (current?.epoch !== epoch) return false
  requestDiscussionResource.write(key, { ...current, ...patch })
  return true
}

export function updateRequestDiscussionCollection(
  key: string,
  epoch: number,
  transform: (current: DiscussionCollection) => DiscussionCollection,
) {
  const current = requestDiscussionResource.peek(key)
  if (current?.epoch !== epoch) return
  const collection = transform(current.collection)
  if (collection === current.collection) return
  updateRequestDiscussion(key, epoch, { collection })
}

export async function syncRequestDiscussionProjections(
  key: string,
  epoch: number,
  request: { activityVersion: number; push: string },
  load: LoadProjectionPage,
) {
  const retained = requestDiscussionResource.peek(key)
  if (retained?.epoch !== epoch) return
  const { projectionRequests } = discussions()
  const { activityVersion, push } = request
  const loading = projectionRequests.get(key)
  if ((loading?.epoch === epoch ? loading.push : retained.projectedPush) === push) return
  const { collection, loadedVersion, projectedPush } = retained
  const loadedAfterPush = projectedPush === null && loadedVersion >= activityVersion
  if (loadedAfterPush || !collection.order.some((id) => collection.byId.get(id)?.anchor?.lines)) {
    projectionRequests.delete(key)
    updateRequestDiscussion(key, epoch, { projectedPush: push })
    return
  }
  const started = { epoch, push }
  projectionRequests.set(key, started)
  const current = () => projectionRequests.get(key) === started && requestDiscussionResource.peek(key)?.epoch === epoch
  try {
    const pages: RequestDiscussionPage[] = []
    let cursor: string | undefined
    let covered = 0
    do {
      const page = await load({ cursor, limit: DISCUSSION_PAGE_MAX })
      if (!current()) return
      pages.push(page)
      covered += page.discussions.length
      cursor = page.next_cursor ?? undefined
    } while (cursor && covered < collection.order.length)
    updateRequestDiscussionCollection(key, epoch, (latest) => pages.reduce(
      (next, page) => mergeRefreshedDiscussionPage(next, page),
      latest,
    ))
    updateRequestDiscussion(key, epoch, { projectedPush: push })
  } catch (error) {
    if (current()) {
      updateRequestDiscussion(key, epoch, {
        error: resourceErrorMessage(error, 'Discussion positions could not be refreshed.'),
      })
    }
  } finally {
    if (projectionRequests.get(key) === started) projectionRequests.delete(key)
  }
}

export function readRequestDiscussionScroll(key: string) {
  return requestDiscussionResource.peek(key)?.scrollTop ?? 0
}

export function readRequestThreadHeights(key: string): ReadonlyMap<string, number> {
  return requestDiscussionResource.peek(key)?.threadHeights ?? new Map()
}

export function writeRequestDiscussionPlace(key: string, place: Pick<RequestDiscussionState, 'scrollTop' | 'threadHeights'>) {
  const state = requestDiscussionResource.peek(key)
  if (state) requestDiscussionResource.write(key, { ...state, ...place })
}

function retainsDiscussion(state: RequestDiscussionState, discussionId: string | undefined) {
  return !discussionId || state.collection.order.includes(discussionId)
}

export function loadRequestDiscussion({
  key,
  focusedDiscussionId,
  load,
}: {
  key: string
  focusedDiscussionId?: string
  load: () => Promise<RequestDiscussionPage | null>
}): true | Promise<true> {
  const retained = requestDiscussionResource.peek(key)
  if (retained && retainsDiscussion(retained, focusedDiscussionId)) return true
  if (retained) {
    const stillRetained = (): true => {
      if (requestDiscussionResource.peek(key)?.epoch !== retained.epoch) throw new Error('Resource is no longer available.')
      return true
    }
    return load().then((incoming) => {
      stillRetained()
      if (incoming) {
        updateRequestDiscussionCollection(key, retained.epoch, (current) => mergeRefreshedDiscussionPage(current, incoming))
      }
      return stillRetained()
    }, stillRetained)
  }
  return requestDiscussionResource.load(key, '', () => loadRequestDiscussionState(load)).then((state) => retainsDiscussion(state, focusedDiscussionId)
    ? true
    : loadRequestDiscussion({ key, focusedDiscussionId, load }))
}
