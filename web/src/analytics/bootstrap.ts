import { createCachedResource } from '../lib/cached-resource'
import { AnalyticsClient } from './client'
import { identityTransition } from './identity'

type AnalyticsBootstrap =
  | { client: AnalyticsClient; eventContext: AnalyticsEventContext }
  | { client: null; eventContext: null }

export const analyticsBootstrapResource = createCachedResource<AnalyticsBootstrap>({
  name: 'analyticsBootstrap',
  maxEntries: 1,
  retainAcrossViewers: true,
})

export async function loadAnalyticsBootstrap(signal: AbortSignal) {
  const config = await fetchAnalyticsRuntimeConfig(signal)
  if (!config) return { client: null, eventContext: null }

  const client = new AnalyticsClient(window.location.origin)
  const eventContext = analyticsEventContext(config)
  registerAnalyticsEventContext(client, eventContext)
  return { client, eventContext }
}

async function fetchAnalyticsRuntimeConfig(signal: AbortSignal) {
  const response = await fetch('/e/config', {
    cache: 'no-store',
    credentials: 'omit',
    headers: { Accept: 'application/json' },
    referrerPolicy: 'no-referrer',
    signal,
  })
  if (!response.ok) throw new Error('Analytics configuration is unavailable.')

  const value: unknown = await response.json()
  const config = parseAnalyticsRuntimeConfig(value)
  if (value !== null && config === null) {
    throw new Error('Analytics configuration is invalid.')
  }
  return config
}

export type AnalyticsEnvironment = 'production' | 'test'

export type AnalyticsRuntimeConfig = {
  environment: AnalyticsEnvironment
  release: string | null
}

function parseAnalyticsRuntimeConfig(value: unknown): AnalyticsRuntimeConfig | null {
  if (value === null) return null
  if (!isRecord(value)) return null

  const { environment, release } = value
  if (
    (environment !== 'production' && environment !== 'test') ||
    (release !== null && typeof release !== 'string')
  ) {
    return null
  }

  return { environment, release }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

export type AnalyticsEventContext = Readonly<{
  environment: AnalyticsRuntimeConfig['environment']
  release: AnalyticsRuntimeConfig['release']
  source: 'browser'
}>

type AnalyticsIdentityClient = Pick<
  AnalyticsClient,
  'get_distinct_id' | 'get_property' | 'identify' | 'register' | 'reset'
>

function analyticsEventContext(
  config: AnalyticsRuntimeConfig,
): AnalyticsEventContext {
  return Object.freeze({
    environment: config.environment,
    release: config.release,
    source: 'browser' as const,
  })
}

function registerAnalyticsEventContext(
  client: Pick<AnalyticsClient, 'register'>,
  context: AnalyticsEventContext,
) {
  client.register(context)
}

export function applyAnalyticsIdentityTransition(
  client: AnalyticsIdentityClient,
  scopeUserId: string | null,
  context: AnalyticsEventContext,
) {
  const transition = identityTransition({
    currentDistinctId: client.get_distinct_id(),
    isSignedIn: Boolean(scopeUserId),
    identifiedUserId: client.get_property('$user_id'),
    scopeUserId,
  })

  if (transition.kind === 'identify') {
    client.identify(transition.scopeUserId)
  } else if (transition.kind === 'reset_and_identify') {
    client.reset()
    registerAnalyticsEventContext(client, context)
    client.identify(transition.scopeUserId)
  } else if (transition.kind === 'reset') {
    client.reset()
    registerAnalyticsEventContext(client, context)
  }
}
