import { clerkApiTokenTemplate } from '@/api/client'
import { forceSignedOut, signedOutPublishableKey } from '@/auth-mode'
import { fetchServerFunction } from '@/lib/stale-build'
import type { RequestAuth } from '@/server/clerk-api-token'
import { publicRequestOrigin } from '@/server/public-origin'
import { serverFunctionFailureResponse } from '@/server/server-function-failure'
import { clerkMiddleware } from '@clerk/tanstack-react-start/server'
import {
  createCsrfMiddleware,
  createMiddleware,
  createStart,
  getGlobalStartContext,
} from '@tanstack/react-start'

const serverFunctionCsrfMiddleware = createCsrfMiddleware({
  filter: (ctx) => ctx.handlerType === 'serverFn',
  origin: (origin, ctx) =>
    origin === publicRequestOrigin(ctx.request.url, process.env.RAILWAY_ENVIRONMENT_ID),
})

const serverFunctionRequestFailureMiddleware = createMiddleware().server(async ({ handlerType, next }) => {
  if (handlerType !== 'serverFn') return next({ context: { serverFunctionRequest: false } })
  try {
    return await next({ context: { serverFunctionRequest: true } })
  } catch (error) {
    const response = serverFunctionFailureResponse(error)
    if (response) return response
    throw error
  }
})

const serverFunctionFailureMiddleware = createMiddleware({ type: 'function' }).server(async ({ next }) => {
  try {
    return await next()
  } catch (error) {
    if (!isServerFunctionRequest()) throw error
    throw serverFunctionFailureResponse(error) ?? error
  }
})

const clerkApiTokenPrewarmMiddleware = createMiddleware().server(({ context, handlerType, next }) => {
  if (handlerType === 'router') {
    const { auth } = context as unknown as { auth: RequestAuth }
    void import('@/server/clerk-api-token')
      .then(({ readClerkApiToken }) => readClerkApiToken(clerkApiTokenTemplate(), auth))
      .catch(() => {})
  }
  return next()
})

function isServerFunctionRequest() {
  const context: unknown = getGlobalStartContext()
  return typeof context === 'object' && context !== null
    && 'serverFunctionRequest' in context && context.serverFunctionRequest === true
}

export const startInstance = createStart(() => {
  return {
    functionMiddleware: [serverFunctionFailureMiddleware],
    requestMiddleware: [
      serverFunctionRequestFailureMiddleware,
      serverFunctionCsrfMiddleware,
      ...(forceSignedOut ? [signedOutAuthMiddleware] : [clerkMiddleware(), clerkApiTokenPrewarmMiddleware]),
    ],
    serverFns: { fetch: fetchServerFunction },
  }
})

const signedOutAuth = {
  actor: null,
  debug: () => ({}),
  factorVerificationAge: null,
  getToken: () => Promise.resolve(null),
  has: () => false,
  isAuthenticated: false,
  orgId: null,
  orgPermissions: null,
  orgRole: null,
  orgSlug: null,
  sessionClaims: null,
  sessionId: null,
  sessionStatus: null,
  tokenType: 'session_token',
  userId: null,
} as const

const signedOutAuthMiddleware = createMiddleware().server(
  ({ next }) =>
    next({
      context: {
        auth: () => signedOutAuth,
        clerkInitialState: {
          __internal_clerk_state: {
            __publishableKey: signedOutPublishableKey,
            __clerk_ssr_state: {
              actor: null,
              factorVerificationAge: null,
              orgId: null,
              orgPermissions: null,
              orgRole: null,
              orgSlug: null,
              organization: null,
              session: null,
              sessionClaims: null,
              sessionId: null,
              sessionStatus: null,
              user: null,
              userId: null,
            },
          },
        },
      },
    }),
)
