import type {
  RequestDiscussion,
  RequestDiscussionPage,
  RequestDiscussionView,
} from './request-discussion-types'
import { isSameDiscussionAuthor } from './request-discussion-author'

export type DiscussionCollection = {
  byId: ReadonlyMap<string, RequestDiscussionView>
  nextCursor: string | null
  order: string[]
  snapshotVersion: number
}

export function includeFocusedDiscussion(
  page: RequestDiscussionPage | null,
  focusedPage: RequestDiscussionPage | null,
) {
  const focused = focusedPage?.discussions[0]
  if (!page || !focused || page.discussions.some(({ id }) => id === focused.id)) return page
  return {
    ...page,
    discussions: [...page.discussions, focused]
      .sort((left, right) => right.opened_position - left.opened_position),
  }
}

export function collectionFromPage(
  page: RequestDiscussionPage,
): DiscussionCollection {
  const byId = new Map<string, RequestDiscussionView>()
  const discussions = [...page.discussions].reverse()
  for (const discussion of discussions) {
    byId.set(discussion.id, {
      ...discussion,
      initiallyResolved: discussion.status === 'Resolved',
    })
  }
  return {
    byId,
    nextCursor: page.next_cursor,
    order: discussions.map(({ id }) => id),
    snapshotVersion: page.snapshot_version,
  }
}

export function appendDiscussionPage(
  collection: DiscussionCollection,
  page: RequestDiscussionPage,
): DiscussionCollection {
  let next = collection
  const older = [...page.discussions].reverse()
  for (const discussion of older) {
    next = mergeDiscussion(next, discussion)
  }
  return {
    ...next,
    nextCursor: page.next_cursor,
    snapshotVersion: Math.max(next.snapshotVersion, page.snapshot_version),
  }
}

export function mergeRefreshedDiscussionPage(
  collection: DiscussionCollection,
  page: RequestDiscussionPage,
): DiscussionCollection {
  let next = collection
  for (const discussion of [...page.discussions].reverse()) {
    next = mergeDiscussion(next, discussion)
  }
  return next
}

export function insertOptimisticDiscussion(
  collection: DiscussionCollection,
  discussion: RequestDiscussionView,
): DiscussionCollection {
  const byId = new Map(collection.byId)
  byId.set(discussion.id, discussion)
  return {
    ...collection,
    byId,
    order: [...collection.order.filter((id) => id !== discussion.id), discussion.id],
  }
}

export function mergeDiscussion(
  collection: DiscussionCollection,
  discussion: RequestDiscussionView,
): DiscussionCollection {
  const optimisticId = discussion.client_discussion_id
  const optimistic = collection.byId.get(optimisticId)
  if (
    optimisticId !== discussion.id &&
    optimistic?.pending !== undefined &&
    isSameDiscussionAuthor(optimistic.author, discussion.author)
  ) {
    return reconcileDiscussionMutation(collection, discussion, optimisticId)
  }
  const previous = collection.byId.get(discussion.id)
  const acknowledgesOptimistic =
    previous?.pending !== undefined && discussion.pending === undefined
  if (
    previous &&
    !acknowledgesOptimistic &&
    discussion.last_activity_position < previous.last_activity_position
  ) {
    return collection
  }
  const byId = new Map(collection.byId)
  const merged = preserveDiscussionUi(previous, discussion)
  if (acknowledgesOptimistic) delete merged.pending
  byId.set(discussion.id, merged)
  const order = previous
    ? collection.order
    : insertByOpenedPosition(collection, discussion)
  return {
    ...collection,
    byId,
    order: unique(order),
  }
}

export function reconcileDiscussionMutation(
  collection: DiscussionCollection,
  discussion: RequestDiscussion,
  optimisticId = discussion.id,
): DiscussionCollection {
  if (optimisticId === discussion.id) {
    return mergeDiscussion(collection, discussion)
  }
  const optimistic = collection.byId.get(optimisticId)
  const current = collection.byId.get(discussion.id)
  const acceptIncoming =
    !current ||
    discussion.last_activity_position >= current.last_activity_position
  const byId = new Map(collection.byId)
  byId.delete(optimisticId)
  let order = collection.order.filter((id) => id !== optimisticId)
  if (acceptIncoming) {
    const merged = preserveDiscussionUi(current ?? optimistic, discussion)
    delete merged.pending
    byId.set(discussion.id, merged)
  }
  if (!order.includes(discussion.id)) {
    order = insertByOpenedPosition(
      { ...collection, byId, order },
      byId.get(discussion.id) ?? discussion,
    )
  }
  return { ...collection, byId, order: unique(order) }
}

function insertByOpenedPosition(
  collection: DiscussionCollection,
  discussion: RequestDiscussionView,
) {
  const index = collection.order.findIndex((id) => {
    const existing = collection.byId.get(id)
    return existing && existing.opened_position > discussion.opened_position
  })
  if (index === -1) return [...collection.order, discussion.id]
  return [
    ...collection.order.slice(0, index),
    discussion.id,
    ...collection.order.slice(index),
  ]
}

export function applyDiscussionChanges(
  collection: DiscussionCollection,
  discussions: RequestDiscussion[],
  throughPosition: number,
): DiscussionCollection {
  let next = collection
  for (const discussion of discussions) {
    next = mergeDiscussion(next, discussion)
  }
  return {
    ...next,
    snapshotVersion: Math.max(next.snapshotVersion, throughPosition),
  }
}

export function markDiscussionFailed(
  collection: DiscussionCollection,
  discussionId: string,
): DiscussionCollection {
  const existing = collection.byId.get(discussionId)
  if (!existing) return collection
  return mergeDiscussion(collection, { ...existing, pending: 'failed' })
}

export function markDiscussionRead(
  collection: DiscussionCollection,
  discussionId: string,
): DiscussionCollection {
  const existing = collection.byId.get(discussionId)
  if (!existing || existing.unread_count === 0) return collection
  return mergeDiscussion(collection, {
    ...existing,
    read_through_position: existing.last_activity_position,
    unread_count: 0,
  })
}

export function restoreDiscussionUnread(
  collection: DiscussionCollection,
  before: RequestDiscussion,
): DiscussionCollection {
  const existing = collection.byId.get(before.id)
  if (!existing || existing.last_activity_position !== before.last_activity_position) return collection
  const byId = new Map(collection.byId)
  byId.set(before.id, {
    ...existing,
    read_through_position: before.read_through_position,
    unread_count: before.unread_count,
  })
  return { ...collection, byId }
}

export function orderedDiscussions(collection: DiscussionCollection) {
  return collection.order.flatMap((id) => {
    const discussion = collection.byId.get(id)
    return discussion ? [discussion] : []
  })
}

export function discussionRepliesAreCollapsed(discussion: RequestDiscussionView) {
  if (discussion.expanded !== undefined) return !discussion.expanded
  return discussion.status === 'Resolved' && Boolean(discussion.initiallyResolved)
}

function unique(values: string[]) {
  return [...new Set(values)]
}

function preserveDiscussionUi(
  current: RequestDiscussionView | undefined,
  incoming: RequestDiscussionView,
): RequestDiscussionView {
  const merged: RequestDiscussionView = {
    ...incoming,
    initiallyResolved:
      current?.initiallyResolved ?? incoming.status === 'Resolved',
  }
  if (current?.expanded !== undefined && merged.expanded === undefined) {
    merged.expanded = current.expanded
  }
  if (current?.pending !== undefined && merged.pending === undefined) {
    merged.pending = current.pending
  }
  const answeredBeforeViewerRead =
    current?.last_activity_position === incoming.last_activity_position &&
    current.read_through_position > incoming.read_through_position
  if (answeredBeforeViewerRead) {
    merged.read_through_position = current.read_through_position
    merged.unread_count = current.unread_count
  }
  return merged
}
