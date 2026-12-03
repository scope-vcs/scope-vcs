import type {
  AnalyticsEnvironment,
  AnalyticsRuntimeConfig,
} from '../analytics/config'
import { publicRequestOrigin } from './public-origin'

type RuntimeEnvironment = Readonly<Record<string, string | undefined>>

export type AnalyticsServerConfig = AnalyticsRuntimeConfig & {
  token: string
  upstreamUrl: string
}

const DEFAULT_POSTHOG_HOST = 'https://us.i.posthog.com'

export function getAnalyticsServerConfig(
  requestUrl: string | URL,
  runtime: RuntimeEnvironment = process.env,
): AnalyticsServerConfig | null {
  const environment = analyticsEnvironment(runtime.SCOPE_ANALYTICS_ENVIRONMENT)
  const origin = canonicalOrigin(runtime.SCOPE_ANALYTICS_ORIGIN)
  const token = trimmed(runtime.POSTHOG_PROJECT_TOKEN)
  const upstreamUrl = captureUpstreamUrl(runtime.POSTHOG_HOST)

  if (
    !environment ||
    !origin ||
    !token ||
    !upstreamUrl ||
    publicRequestOrigin(requestUrl, runtime.RAILWAY_ENVIRONMENT_ID) !== origin ||
    !deploymentMatches(environment, runtime.RAILWAY_ENVIRONMENT_NAME)
  ) {
    return null
  }

  return {
    environment,
    release: trimmed(runtime.SCOPE_ANALYTICS_RELEASE),
    token,
    upstreamUrl,
  }
}

export function publicAnalyticsConfig(
  config: AnalyticsServerConfig | null,
): AnalyticsRuntimeConfig | null {
  return config && { environment: config.environment, release: config.release }
}

function analyticsEnvironment(value: string | undefined): AnalyticsEnvironment | null {
  const normalized = trimmed(value)
  return normalized === 'production' || normalized === 'test' ? normalized : null
}

function canonicalOrigin(value: string | undefined) {
  const normalized = trimmed(value)
  if (!normalized) return null

  const url = httpUrl(normalized)
  return url && url.pathname === '/' ? url.origin : null
}

function captureUpstreamUrl(value: string | undefined) {
  const url = httpUrl(trimmed(value) ?? DEFAULT_POSTHOG_HOST)
  return url && `${url.origin}${url.pathname.replace(/\/+$/, '')}/e/`
}

function httpUrl(value: string) {
  try {
    const url = new URL(value)
    if (
      (url.protocol !== 'https:' && url.protocol !== 'http:') ||
      url.username ||
      url.password ||
      url.search ||
      url.hash
    ) {
      return null
    }
    return url
  } catch {
    return null
  }
}

function deploymentMatches(
  environment: AnalyticsEnvironment,
  railwayEnvironment: string | undefined,
) {
  const railway = trimmed(railwayEnvironment)
  if (!railway) return true
  return environment === 'production' ? railway === 'production' : railway !== 'production'
}

function trimmed(value: string | undefined) {
  const result = value?.trim()
  return result === undefined || result === '' ? null : result
}
