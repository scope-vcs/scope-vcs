type RouteMatchStatus = { status: string }

export function routeNeedsRetry(matches: readonly RouteMatchStatus[]) {
  return matches.some(({ status }) => status === 'error' || status === 'notFound')
}

export function routeHasPending(matches: readonly RouteMatchStatus[]) {
  return matches.some(({ status }) => status === 'pending')
}

export function viewerSessionRefresh({
  matches,
  previous,
  renderedViewerId,
  userId,
}: {
  matches: readonly RouteMatchStatus[]
  previous: string | null | undefined
  renderedViewerId: string | null | undefined
  userId: string | null
}) {
  if (previous !== undefined && previous !== userId) return true
  if (userId === null) return false
  if (previous === undefined && renderedViewerId !== userId) return true
  return previous === undefined && routeNeedsRetry(matches)
}
