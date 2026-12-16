import { randomBytes } from 'node:crypto'
import { definePlugin } from 'nitro'

import runner from '../../presentation-runner/index.html?raw'
import distribution from '../../../cli/distribution/targets.json'
import { forceSignedOut } from '../auth-mode'
import { analyticsEndpointResponse } from './analytics-proxy'
import { cliInstallerResponse } from './cli-installers'
import { presentationRunnerResponse } from './presentation-runner'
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
    const demo = presentationRunnerResponse(request, runner,
      process.env.VITE_SCOPE_PRESENTATION_ORIGIN, process.env.SCOPE_PRESENTATION_PARENT_ORIGIN)
    if (demo) return demo
    if (import.meta.env.DEV && new URL(request.url).pathname === '/__scope_demo') {
      return new Response(runner, { headers: {
        'content-type': 'text/html; charset=utf-8',
        'content-security-policy': "sandbox allow-scripts; frame-ancestors 'self'",
        'referrer-policy': 'no-referrer',
      } })
    }
    const nonce = randomBytes(18).toString('base64')
    request.headers.set(CSP_NONCE_HEADER, nonce)
    return secureResponse(compressResponse(request, await route(request)), {
      clerkOrigin,
      presentationOrigin: process.env.VITE_SCOPE_PRESENTATION_ORIGIN,
      nonce,
      production: process.env.NODE_ENV === 'production',
    })
  }
  nitroApp.hooks.hook('close', shutdownTelemetry)
})
