import { parseRequestBacklogQuery } from '../../../api/request-backlog-input'
import type { RequestBacklogItemResponse, RequestBacklogPageResponse } from '../../../api/types.generated'
import { requestAskerName, requestAskOriginLabel } from '../detail/request-detail-model'

export const REQUEST_ASKS_SIDEBAR_QUERY = parseRequestBacklogQuery({ sort: 'newest' })

export const REQUEST_ASKS_SIDEBAR_PAGE_SIZE = 20

export const REQUEST_ASKS_SIDEBAR_FOLDED = 5

export function appendBacklogPage(
  current: RequestBacklogPageResponse,
  incoming: RequestBacklogPageResponse,
): RequestBacklogPageResponse {
  const rows = new Map(current.requests.map((item) => [item.id, item]))
  for (const item of incoming.requests) rows.set(item.id, item)
  return { ...incoming, requests: [...rows.values()] }
}

export function requestBacklogSource(item: Pick<RequestBacklogItemResponse, 'asker' | 'handle' | 'origin'>) {
  return [item.handle, item.asker && requestAskerName(item.asker), requestAskOriginLabel(item.origin)]
    .filter(Boolean)
    .join(' · ')
}

export function requestAsksShown(
  items: readonly Pick<RequestBacklogItemResponse, 'id'>[],
  expanded: boolean,
  selectedId: string | undefined,
) {
  if (expanded) return items.length
  const selected = items.findIndex(({ id }) => id === selectedId)
  return Math.min(items.length, Math.max(REQUEST_ASKS_SIDEBAR_FOLDED, selected + 1))
}
