import type { RequestDetailResponse, RequestListItemResponse, RequestStackNodeResponse } from '../../../api/types.generated'
import { REQUEST_QUEUE_SECTION_ORDER, type RequestQueuePages } from './request-list-model'
import { stackRequestRows } from './request-workspace-stack'

type Node = Pick<RequestStackNodeResponse, 'id' | 'handle' | 'title' | 'state'> & {
  stack_parent: { kind: 'available'; request: { id: string } } | { kind: 'unavailable' } | null
  mergeability?: RequestListItemResponse['mergeability']
  change?: RequestListItemResponse['change']
}

export function reviewStack(detail: RequestDetailResponse, pages?: RequestQueuePages) {
  const { request, stack_navigation: navigation } = detail
  if (!request.change) return []
  const nodes = new Map<string, Node>()
  for (const section of REQUEST_QUEUE_SECTION_ORDER) {
    for (const item of pages?.[section].requests ?? []) {
      const row = item.request
      if (row.change) nodes.set(row.id, row)
    }
  }

  const chain = [...navigation.ancestors, request]
  for (const [index, node] of chain.entries()) {
    const parent = chain[index - 1]
    const cached = nodes.get(node.id)
    nodes.set(node.id, {
      ...node,
      mergeability: 'mergeability' in node ? node.mergeability
        : cached?.change?.head_oid === node.head_oid ? cached.mergeability : undefined,
      stack_parent: parent ? { kind: 'available', request: parent }
        : navigation.ancestors_unavailable ? { kind: 'unavailable' } : null,
    })
  }
  for (const node of navigation.children.requests) {
    const cached = nodes.get(node.id)
    nodes.set(node.id, {
      ...node,
      mergeability: cached?.change?.head_oid === node.head_oid ? cached.mergeability : undefined,
      stack_parent: { kind: 'available', request },
    })
  }
  const rows = stackRequestRows(Array.from(nodes.values(), (node) => ({ item: { request: node } })))
  const stack = rows.find(({ row }) => row.item.request.id === request.id)?.stack
  return rows.filter((entry) => entry.stack === stack).map(({ row, placement }) => ({ node: row.item.request, placement }))
}
