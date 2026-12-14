import { randomBytes } from 'node:crypto'
import { definePlugin } from 'nitro'

import distribution from '../../../cli/distribution/targets.json'
import { forceSignedOut } from '../auth-mode'
import { analyticsEndpointResponse } from './analytics-proxy'
import { cliInstallerResponse } from './cli-installers'
import { readinessResponse } from './readiness'
import { compressResponse } from './response-compression'
import { clerkFrontendOrigin, CSP_NONCE_HEADER, secureResponse } from './security-headers'
import { shutdownTelemetry } from './telemetry-shutdown'

export default definePlugin((nitroApp) => {
  const fetch = nitroApp.fetch
  const clerkOrigin = forceSignedOut
    ? null
    : clerkFrontendOrigin(process.env.VITE_CLERK_PUBLISHABLE_KEY ?? process.env.CLERK_PUBLISHABLE_KEY)

  const route = async (request: Request) =>
    (await cliInstallerResponse(request, distribution.targets))
      ?? (await analyticsEndpointResponse(request))
      ?? (request.method === 'GET' && new URL(request.url).pathname === '/readyz'
        ? readinessResponse()
        : fetch(request))

  nitroApp.fetch = async (request) => {
    const nonce = randomBytes(18).toString('base64')
    request.headers.set(CSP_NONCE_HEADER, nonce)
    return secureResponse(compressResponse(request, await route(request)), {
      clerkOrigin,
      nonce,
      production: process.env.NODE_ENV === 'production',
    })
  }
  nitroApp.hooks.hook('close', shutdownTelemetry)
})
