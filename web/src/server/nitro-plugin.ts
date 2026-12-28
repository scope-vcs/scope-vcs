import { randomBytes } from 'node:crypto'
import { definePlugin } from 'nitro'

import runner from '../../presentation-runner/index.html?raw'
import distribution from '../../../cli/distribution/targets.json'
import { forceSignedOut } from '../auth-mode'
import { analyticsEndpointResponse } from './analytics-proxy'
import { exitDespiteClerkKeyRefresh } from './clerk-key-refresh-shutdown'
import { cliInstallerResponse } from './cli-installers'
import { presentationRunnerResponse, runnerResponse } from './presentation-runner'
import { readinessResponse } from './readiness'
import { compressResponse } from './response-compression'
import { clerkFrontendOrigin, CSP_NONCE_HEADER, secureResponse } from './security-headers'
import { revalidateServerFunction } from './server-function-revalidation'
import { shareSignedOutAnswer } from './signed-out-answer-sharing'
import { shutdownTelemetry } from './telemetry-shutdown'
import { warmStart } from './warm-start'

export default definePlugin((nitroApp) => {
  const fetch = nitroApp.fetch
  const clerkOrigin = forceSignedOut
    ? null
    : clerkFrontendOrigin(process.env.VITE_CLERK_PUBLISHABLE_KEY ?? process.env.CLERK_PUBLISHABLE_KEY)

  const route = async (request: Request) =>
    (await cliInstallerResponse(request, distribution.targets))
      ?? (await analyticsEndpointResponse(request))
      ?? (request.method === 'GET' && new URL(request.url).pathname === '/readyz'
        ? warmed.then(() => readinessResponse())
        : withoutCachedAssetFailure(await fetch(request)))

  nitroApp.fetch = async (request) => {
    const visual = presentationRunnerResponse(request, runner,
      process.env.VITE_SCOPE_PRESENTATION_ORIGIN, process.env.SCOPE_PRESENTATION_PARENT_ORIGIN)
    if (visual) return visual
    if (import.meta.env.DEV && new URL(request.url).pathname === '/__scope_visual') return runnerResponse(runner, "'self'")
    const nonce = randomBytes(18).toString('base64')
    const answer = async (asked: Request) => {
      asked.headers.set(CSP_NONCE_HEADER, nonce)
      return compressResponse(asked, await revalidateServerFunction(asked, await route(asked)))
    }
    return secureResponse(await shareSignedOutAnswer(request, answer), {
      clerkOrigin,
      presentationOrigin: process.env.VITE_SCOPE_PRESENTATION_ORIGIN,
      nonce,
      production: process.env.NODE_ENV === 'production',
    })
  }
  const warmed = import.meta.env.PROD
    ? warmStart(async (request) => nitroApp.fetch(request))
    : Promise.resolve()
  nitroApp.hooks.hook('close', async () => {
    await shutdownTelemetry()
    exitDespiteClerkKeyRefresh()
  })
})

function withoutCachedAssetFailure(response: Response) {
  if (response.status >= 400 && response.headers.get('cache-control')?.includes('immutable')) {
    response.headers.set('cache-control', 'no-store')
  }
  return response
}
