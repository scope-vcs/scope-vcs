import type { RequestAskOriginResponse, RequestAskerResponse, RequestBacklogItemResponse } from '../../api/types.generated'

export function isOwnerAsk(owner: string, origin: RequestAskOriginResponse, asker: RequestAskerResponse | null) {
  return origin.kind === 'native' && asker?.kind === 'user' && asker.user.handle === owner
}

export function featuredAsk(owner: string, asks: RequestBacklogItemResponse[]) {
  const invitations = asks.filter(ask => isOwnerAsk(owner, ask.origin, ask.asker))
  return invitations.find(ask => !ask.worker) ?? invitations[0]
}
