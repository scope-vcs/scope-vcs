import type { ConnectedAgentsResponse } from '../../api/types.generated'
import { createCachedResource } from '../../lib/cached-resource'

export const connectedAgentsResource =
  createCachedResource<ConnectedAgentsResponse>({ name: 'connectedAgents', maxEntries: 1 })

export function connectedAgentsIdentity(viewerId: string) {
  return `connected-agents\0${viewerId}`
}
