import { safeFrontendErrorFrames, safeFrontendErrorName } from './error-location'
import { analyticsRouteForName, type AnalyticsRoute } from './routes'

const transportPropertyNames = [
  '$user_id',
  'distinct_id',
] as const

const campaignPropertyNames = [
  'utm_campaign',
  'utm_medium',
  'utm_source',
] as const

const campaignValuePattern = /^[a-zA-Z0-9._-]{1,80}$/
const releaseValuePattern = /^[a-zA-Z0-9._-]{1,120}$/
const errorKinds = new Set([
  'aggregate_error',
  'dom_error',
  'eval_error',
  'range_error',
  'reference_error',
  'syntax_error',
  'type_error',
  'unknown_error',
  'uri_error',
])
const errorOrigins = new Set(['hydration', 'promise', 'route', 'window'])
const webVitalMetrics = new Set(['CLS', 'INP', 'LCP'])
const runLogTriggers = new Set(['job_click', 'list_click', 'page_load'])
const runLogSources = new Set(['fetched', 'stored'])
const marketingCtaActions = new Set(['copy_install_command', 'scroll_install'])
const installPlatforms = new Set(['posix', 'windows'])

type PageViewContext = {
  origin: string
  referrer: string
  search: string
}

export function pageViewProperties(
  route: AnalyticsRoute,
  context: PageViewContext,
): Properties {
  const search = new URLSearchParams(context.search)
  return pageProperties(route, context.origin, (name) => search.get(name), context.referrer)
}

function pageProperties(
  route: AnalyticsRoute,
  origin: string,
  campaignValue: (name: string) => Property,
  referrerValue: Property,
): Properties {
  const properties: Properties = {
    $current_url: `${origin}${route.path}`,
    $host: new URL(origin).host,
    $pathname: route.path,
    route_name: route.name,
  }
  for (const propertyName of campaignPropertyNames) {
    const value = campaignValue(propertyName)
    if (typeof value === 'string' && campaignValuePattern.test(value)) {
      properties[propertyName] = value
    }
  }
  const referrer = typeof referrerValue === 'string' ? externalReferrer(referrerValue, origin) : null
  if (referrer) {
    properties.$referrer = referrer.origin
    properties.$referring_domain = referrer.host
  }
  return properties
}

export function createPrivacyBoundary(origin: string) {
  const siteOrigin = new URL(origin).origin
  return (capture: CaptureResult | null) => sanitizeCapture(capture, siteOrigin)
}

export function sanitizeCapture(
  capture: CaptureResult | null,
  siteOrigin: string,
): CaptureResult | null {
  if (!capture) return null

  if (capture.event === 'diagnostics:frontend_error') {
    return sanitizeFrontendError(capture)
  }

  if (capture.event === 'diagnostics:web_vital') {
    return sanitizeWebVital(capture)
  }

  if (capture.event === 'runs:log_timing') {
    return sanitizeRunLogTiming(capture)
  }

  if (capture.event === 'marketing:cta_click') {
    return sanitizeMarketingCtaClick(capture)
  }

  if (capture.event !== '$pageview') return null

  const route = safeRoute(capture.properties.route_name)
  if (!route) return null

  return finalizeCapture(capture, pageProperties(
    route,
    new URL(siteOrigin).origin,
    (name) => capture.properties[name],
    capture.properties.$referrer,
  ))
}

function finalizeCapture(capture: CaptureResult, properties: Properties) {
  const sanitized = { ...capture, properties: { ...transportProperties(capture.properties), ...properties } }
  delete sanitized.$set
  delete sanitized.$set_once
  delete sanitized.$unset
  return sanitized
}

function transportProperties(properties: Properties) {
  const allowed: Properties = {
    $geoip_disable: true,
    $process_person_profile: false,
  }
  for (const propertyName of transportPropertyNames) {
    const value = properties[propertyName]
    if (isPostHogProperty(value)) allowed[propertyName] = value
  }
  if (properties.environment === 'production' || properties.environment === 'test') {
    allowed.environment = properties.environment
  }
  if (properties.release === null) {
    allowed.release = null
  } else if (
    typeof properties.release === 'string'
    && releaseValuePattern.test(properties.release)
  ) {
    allowed.release = properties.release
  }
  if (properties.source === 'browser') allowed.source = 'browser'
  return allowed
}

function sanitizeFrontendError(capture: CaptureResult) {
  const { error_kind: errorKind, error_origin: errorOrigin } = capture.properties
  const route = safeRoute(capture.properties.route_name)
  if (
    !route
    || typeof errorKind !== 'string'
    || !errorKinds.has(errorKind)
    || typeof errorOrigin !== 'string'
    || !errorOrigins.has(errorOrigin)
  ) {
    return null
  }

  const errorName = safeFrontendErrorName(capture.properties.error_name)
  const errorFrames = safeFrontendErrorFrames(capture.properties.error_frames)
  return finalizeCapture(capture, {
    error_kind: errorKind,
    error_origin: errorOrigin,
    ...errorName && { error_name: errorName },
    ...errorFrames && { error_frames: errorFrames },
    route_name: route.name,
  })
}

function sanitizeWebVital(capture: CaptureResult) {
  const { metric, value } = capture.properties
  const route = safeRoute(capture.properties.route_name)
  if (
    !route
    || typeof metric !== 'string'
    || !webVitalMetrics.has(metric)
    || typeof value !== 'number'
    || !Number.isFinite(value)
    || value < 0
    || value > (metric === 'CLS' ? 100 : 600_000)
  ) {
    return null
  }

  return finalizeCapture(capture, {
    metric,
    route_name: route.name,
    value,
  })
}

function sanitizeRunLogTiming(capture: CaptureResult) {
  const {
    duration_ms: durationMs,
    log_bytes: logBytes,
    log_source: logSource,
    route_name: routeName,
    trigger,
  } = capture.properties
  if (
    routeName !== 'repository_run'
    || !isMember(runLogTriggers, trigger)
    || !isMember(runLogSources, logSource)
    || !isCount(durationMs)
    || durationMs > 600_000
    || !isCount(logBytes)
  ) {
    return null
  }

  return finalizeCapture(capture, {
    duration_ms: durationMs,
    log_bytes: logBytes,
    log_source: logSource,
    route_name: routeName,
    trigger,
  })
}

function sanitizeMarketingCtaClick(capture: CaptureResult) {
  const { action, platform } = capture.properties
  const route = safeRoute(capture.properties.route_name)
  if (
    !route
    || !isMember(marketingCtaActions, action)
    || !isMember(installPlatforms, platform)
  ) {
    return null
  }

  return finalizeCapture(capture, {
    action,
    platform,
    route_name: route.name,
  })
}

function isMember(values: ReadonlySet<string>, value: Property): value is string {
  return typeof value === 'string' && values.has(value)
}

function isCount(value: Property): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0
}

function safeRoute(routeName: Property) {
  return typeof routeName === 'string'
    ? analyticsRouteForName(routeName)
    : null
}

function externalReferrer(referrer: string, siteOrigin: string) {
  if (!referrer) return null

  try {
    const parsed = new URL(referrer)
    return parsed.origin === new URL(siteOrigin).origin ? null : parsed
  } catch {
    return null
  }
}

function isPostHogProperty(value: Property): value is Property {
  return value !== undefined
}

export type Property = unknown
export type Properties = Record<string, Property>

export type CaptureResult = {
  event: string
  properties: Properties
  uuid: string
  timestamp?: string
  $set?: Properties
  $set_once?: Properties
  $unset?: string[]
}
