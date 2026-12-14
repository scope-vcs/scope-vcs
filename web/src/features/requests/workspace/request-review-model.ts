import type {
  RequestBacklogItemResponse, RequestQueueItemResponse, RequestQueueNextStep, RequestQueueSection,
} from '../../../api/types.generated'
import { REQUEST_QUEUE_SECTION_ORDER, type RequestQueuePages } from './request-list-model'

export const reviewGroups = {
  drafts: 'Private drafts',
  mine: 'My requests',
  needs_you: 'Needs you',
  unclaimed: 'Unclaimed',
  waiting: 'Waiting on others',
  open: 'Open requests',
  asks: 'Open asks',
  set_aside: 'Set aside',
  snoozed: 'Snoozed',
  done: 'Done',
}
export type ReviewGroup = keyof typeof reviewGroups
export type ReviewSource = RequestQueueSection | 'asks'
type ReviewRow =
  | { item: RequestQueueItemResponse; request: RequestQueueItemResponse['request'] }
  | { item: null; request: RequestBacklogItemResponse }

export const nextSteps: Record<RequestQueueNextStep, string> = {
  approve_checks: 'Approve checks',
  fix_checks: 'Fix checks',
  merge: 'Merge',
  reply: 'Reply',
  review: 'Review',
  revisit: 'Revisit',
  submit: 'Submit',
  update: 'Update',
  wait: 'Wait',
  done: 'Done',
}

function groupFor(item: RequestQueueItemResponse, maintainer: boolean): ReviewGroup {
  const { request, attention } = item
  if (attention.group === 'done') return 'done'
  if (!maintainer) {
    if (attention.reason === 'authored') return request.state === 'Draft' ? 'drafts' : 'mine'
    return attention.reason === 'invited' ? 'needs_you' : 'open'
  }
  if (attention.reason === 'snoozed') return 'snoozed'
  if (attention.reason === 'waiting' || attention.reason === 'claimed_elsewhere') return 'waiting'
  return attention.group
}

export function groupReviews(
  pages: RequestQueuePages | undefined,
  asks: readonly RequestBacklogItemResponse[],
  maintainer: boolean,
) {
  const seen = new Set<string>()
  const groups = new Map<ReviewGroup, ReviewRow[]>()
  function add(group: ReviewGroup, row: ReviewRow) {
    if (seen.has(row.request.id)) return
    seen.add(row.request.id)
    const list = groups.get(group) ?? []
    list.push(row)
    groups.set(group, list)
  }
  for (const section of REQUEST_QUEUE_SECTION_ORDER) {
    for (const item of pages?.[section].requests ?? []) {
      add(groupFor(item, maintainer), { item, request: item.request })
    }
  }
  for (const request of asks) add('asks', { item: null, request })
  return groups
}

export function stackMembers(groups: Map<ReviewGroup, ReviewRow[]>) {
  const members = new Set<string>()
  for (const rows of groups.values()) {
    for (const { item } of rows) {
      if (!item) continue
      const { id, stack_parent: parent, change } = item.request
      if (parent || change?.base.kind === 'request') members.add(id)
      if (parent?.kind === 'available') members.add(parent.request.id)
    }
  }
  return members
}

const reviewPageSize = 4
export function reviewPage(rows: ReviewRow[], page: number, selectedId?: string) {
  const selected = rows.findIndex(({ request }) => request.id === selectedId)
  const last = Math.max(0, Math.ceil(rows.length / reviewPageSize) - 1)
  const current = selected >= 0 ? Math.floor(selected / reviewPageSize) : Math.min(last, page)
  const start = current * reviewPageSize
  return { current, start, last, selected, visible: rows.slice(start, start + reviewPageSize) }
}
