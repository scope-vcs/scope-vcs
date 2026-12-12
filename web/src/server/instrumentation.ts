import type { IncomingMessage } from 'node:http'
import { createRequire } from 'node:module'
import { context, propagation, trace, SpanKind } from '@opentelemetry/api'
import { AsyncLocalStorageContextManager } from '@opentelemetry/context-async-hooks'
import { W3CTraceContextPropagator } from '@opentelemetry/core'
import { OTLPLogExporter } from '@opentelemetry/exporter-logs-otlp-http'
import { OTLPTraceExporter } from '@opentelemetry/exporter-trace-otlp-http'
import { logs } from '@opentelemetry/api-logs'
import { registerInstrumentations } from '@opentelemetry/instrumentation'
import { HttpInstrumentation } from '@opentelemetry/instrumentation-http'
import { UndiciInstrumentation } from '@opentelemetry/instrumentation-undici'
import { resourceFromAttributes } from '@opentelemetry/resources'
import { BatchLogRecordProcessor, LoggerProvider } from '@opentelemetry/sdk-logs'
import {
  BatchSpanProcessor,
  TracerProvider,
  ParentBasedSampler,
  SamplingDecision,
  type Sampler,
  type SamplingResult,
} from '@opentelemetry/sdk-trace'
import { serverLog } from './log'
import { AllowedAttributesExporter } from './telemetry-allowed-attributes'
import { registerTelemetryShutdown } from './telemetry-shutdown'
import { analyticsRouteForPathname } from '../analytics/routes'

type RuntimeEnvironment = Readonly<Record<string, string | undefined>>

const DEFAULT_POSTHOG_HOST = 'https://us.i.posthog.com'
const OTLP_REDIRECT_VARIABLE =
  /^OTEL_EXPORTER_OTLP_(?:(?:TRACES|LOGS)_)?(?:ENDPOINT|HEADERS)$/

const INJECTED_OTLP_VARIABLES_MESSAGE =
  'PostHog telemetry export disabled because Railway still injects OTEL_EXPORTER_OTLP endpoint or header variables; disable Railway tracing for this service'

type TelemetryConfig =
  | {
    enabled: true
    headers: { Authorization: string }
    logsUrl: string
    resourceAttributes: Record<string, string>
    tracesUrl: string
  }
  | { enabled: false; reason: 'unconfigured' | 'injected-otlp-variables' }

function getTelemetryConfig(
  runtime: RuntimeEnvironment = process.env,
): TelemetryConfig {
  const token = trimmed(runtime.POSTHOG_PROJECT_TOKEN)
  if (!token) return { enabled: false, reason: 'unconfigured' }
  if (Object.keys(runtime).some((name) => OTLP_REDIRECT_VARIABLE.test(name) && trimmed(runtime[name]))) {
    return { enabled: false, reason: 'injected-otlp-variables' }
  }
  const host = (trimmed(runtime.POSTHOG_HOST) ?? DEFAULT_POSTHOG_HOST).replace(/\/+$/, '')

  return {
    enabled: true,
    headers: { Authorization: `Bearer ${token}` },
    logsUrl: `${host}/i/v1/logs`,
    resourceAttributes: resourceAttributes(runtime),
    tracesUrl: `${host}/i/v1/traces`,
  }
}

function resourceAttributes(runtime: RuntimeEnvironment) {
  const attributes: Record<string, string> = { 'service.name': 'web' }
  const release = trimmed(runtime.SCOPE_ANALYTICS_RELEASE)
  if (release) attributes['service.version'] = release
  const environment = trimmed(runtime.RAILWAY_ENVIRONMENT_NAME)
  if (environment) attributes['deployment.environment.name'] = environment
  return attributes
}

function trimmed(value: string | undefined) {
  const result = value?.trim()
  return result === undefined || result === '' ? null : result
}

class ServerRequestSampler implements Sampler {
  shouldSample(...[, , , kind]: Parameters<Sampler['shouldSample']>): SamplingResult {
    return {
      decision: kind === SpanKind.SERVER
        ? SamplingDecision.RECORD_AND_SAMPLED
        : SamplingDecision.NOT_RECORD,
    }
  }

  toString() {
    return 'ServerRequestSampler'
  }
}

function requestTraceSampler(): Sampler {
  return new ParentBasedSampler({ root: new ServerRequestSampler() })
}

const SERVER_FUNCTION_ROUTE = '/_serverFn'

function requestSpanRoute(pathname: string) {
  if (pathname.startsWith(`${SERVER_FUNCTION_ROUTE}/`)) return SERVER_FUNCTION_ROUTE
  return analyticsRouteForPathname(pathname)?.path ?? null
}

const UNTRACED_PATHS = new Set(['/healthz', '/readyz'])

function requestPathname(request: IncomingMessage) {
  return new URL(request.url ?? '/', 'http://localhost').pathname
}

const config = getTelemetryConfig()

function patchHttpServerModules() {
  const requireBuiltin = createRequire(import.meta.url)
  requireBuiltin('http')
  requireBuiltin('https')
}

if (config.enabled) {
  const resource = resourceFromAttributes(config.resourceAttributes)
  const tracerProvider = new TracerProvider({
    resource,
    sampler: requestTraceSampler(),
    spanProcessors: [
      new BatchSpanProcessor({
        exporter: new AllowedAttributesExporter(new OTLPTraceExporter({
          headers: config.headers,
          url: config.tracesUrl,
        })),
      }),
    ],
  })
  trace.setGlobalTracerProvider(tracerProvider)
  context.setGlobalContextManager(new AsyncLocalStorageContextManager())
  propagation.setGlobalPropagator(new W3CTraceContextPropagator())

  const loggerProvider = new LoggerProvider({
    processors: [
      new BatchLogRecordProcessor({
        exporter: new OTLPLogExporter({
          headers: config.headers,
          url: config.logsUrl,
        }),
      }),
    ],
    resource,
  })
  logs.setGlobalLoggerProvider(loggerProvider)

  registerInstrumentations({
    instrumentations: [
      new HttpInstrumentation({
        disableOutgoingRequestInstrumentation: true,
        ignoreIncomingRequestHook: (request) => UNTRACED_PATHS.has(requestPathname(request)),
        requestHook: (span, request) => {
          const incoming = request as IncomingMessage
          const route = requestSpanRoute(requestPathname(incoming))
          if (!route) return
          span.setAttribute('http.route', route)
          span.updateName(`${incoming.method} ${route}`)
        },
      }),
      new UndiciInstrumentation(),
    ],
  })

  patchHttpServerModules()

  registerTelemetryShutdown(async () => {
    await Promise.allSettled([tracerProvider.shutdown(), loggerProvider.shutdown()])
  })
} else if (config.reason === 'injected-otlp-variables') {
  serverLog('error', INJECTED_OTLP_VARIABLES_MESSAGE)
}
