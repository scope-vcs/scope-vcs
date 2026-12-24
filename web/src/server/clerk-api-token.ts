import { auth } from '@clerk/tanstack-react-start/server'
import { createClerkApiTokenCache } from './clerk-api-token-cache'

type SessionAuth = Awaited<ReturnType<typeof auth>>
type MachineAuth = { tokenType: 'api_key' | 'm2m_token' | 'oauth_token' | null }

export type RequestAuth = () => SessionAuth | MachineAuth | Promise<SessionAuth>

const clerkApiTokens = createClerkApiTokenCache()

export async function readClerkApiToken(template: string, requestAuth: RequestAuth = auth) {
  const session = await requestAuth()
  if (session.tokenType !== 'session_token' || !session.isAuthenticated) {
    return null
  }
  return clerkApiTokens.read(
    { sessionId: session.sessionId, template, userId: session.userId },
    () => session.getToken({ template }),
  )
}
