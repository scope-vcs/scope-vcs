import { setTimeout as delay } from 'node:timers/promises'
import { clerkClient } from '@clerk/tanstack-react-start/server'
import { setClerkKeyRefreshBusy } from './clerk-key-refresh-shutdown'
import { serverLog } from './log'

const checkEveryMs = 1_000
const retryAfterMs = 60_000

let started = false

export function keepClerkKeysFresh() {
  if (started || process.env.CLERK_JWT_KEY || !process.env.CLERK_SECRET_KEY) return
  started = true
  void refreshExpiredKeys()
}

async function refreshExpiredKeys() {
  for (;;) {
    setClerkKeyRefreshBusy(true)
    try {
      const { keys } = await clerkClient().jwks.getJwks()
      const publishedKeyId = keys?.[0]?.kid
      while (publishedKeyId && await libraryFindsKey(publishedKeyId)) await idle(checkEveryMs)
    } catch (error) {
      serverLog('warn', 'Clerk key refresh failed', { error: error instanceof Error ? error.message : String(error) })
    }
    await idle(retryAfterMs)
  }
}

async function libraryFindsKey(kid: string) {
  const unsignedToken = `${Buffer.from(JSON.stringify({ kid })).toString('base64url')}.e30.e30`
  const { reason } = await clerkClient().authenticateRequest(new Request('https://scope.invalid/', {
    headers: { authorization: `Bearer ${unsignedToken}` },
  }))
  return reason === 'token-invalid-algorithm'
}

async function idle(durationMs: number) {
  setClerkKeyRefreshBusy(false)
  await delay(durationMs, undefined, { ref: false })
  setClerkKeyRefreshBusy(true)
}
