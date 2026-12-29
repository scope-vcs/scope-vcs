import { listAgentsForRequest, parseAgentAccess, setAgentAccessForRequest } from '@/api/agents'
import { createServerFn } from '@tanstack/react-start'

export const loadAgents = createServerFn({ method: 'GET' }).handler(listAgentsForRequest)

export const setAgentAccess = createServerFn({ method: 'POST' })
  .validator(parseAgentAccess)
  .handler(({ data }) => setAgentAccessForRequest(data))
