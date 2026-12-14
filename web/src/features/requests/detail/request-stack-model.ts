import type { RequestChildrenPageResponse, RequestSummaryResponse } from '@/api/types.generated'

export function stackContinuation(children: RequestChildrenPageResponse) {
  const open = children.requests.filter((node) => node.state === 'Open')
  const more = children.next_cursor !== null
  return { open, more, next: !more && open.length === 1 ? open[0] : undefined }
}

export async function afterStackMerge(
  children: RequestChildrenPageResponse,
  stillHere: () => boolean,
  load: (id: string) => Promise<Pick<RequestSummaryResponse, 'id' | 'state'> | undefined>,
) {
  if (!stillHere()) return null
  const continuation = stackContinuation(children)
  if (continuation.next) {
    const request = await load(continuation.next.id)
    if (!stillHere() || request?.id !== continuation.next.id || request.state !== 'Open') return null
  }
  return continuation
}
