import { createApiClient } from './client'
import { object, text } from './input-primitives'
import { ApiRouteTemplates, type SetAgentAccessRequest } from './types.generated'
import { ConnectedAgentsResponseValidator } from './validators.generated'

export function parseAgentAccess(input: unknown): SetAgentAccessRequest {
  const { client_id, allowed } = object(input)
  if (typeof allowed !== 'boolean') throw new Error('Agent access is invalid.')
  return { allowed, client_id: text(client_id, 'Agent', 1024) }
}

export function listAgentsForRequest() {
  return createApiClient().get(ApiRouteTemplates.accountAgents, ConnectedAgentsResponseValidator, { auth: 'required' })
}

export function setAgentAccessForRequest(body: SetAgentAccessRequest) {
  return createApiClient().put(ApiRouteTemplates.accountAgents, ConnectedAgentsResponseValidator, { auth: 'required', body })
}
