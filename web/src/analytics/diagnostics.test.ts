import assert from 'node:assert/strict'
import test, { type TestContext } from 'node:test'
import {
  captureMarketingCtaClick,
  captureRunLogTiming,
  classifyFrontendError,
  reportFrontendError,
} from './diagnostics'
import { createDocumentVitalAttribution, installBrowserDiagnostics } from './browser-diagnostics'

test('buffered frontend errors and run log timings retain occurrence context through gating and reinstall', (t) => {
  const { browser, installations } = diagnosticBrowser(t)
  t.mock.timers.enable({ apis: ['Date'], now: Date.parse('2026-10-08T18:00:00.000Z') })
  const captures: Array<{ event: string; properties: Record<string, number | string | null>; timestamp?: string }> = []
  Object.assign(browser, { location: { pathname: '/private-owner/private-repo/requests/private-id/changes' } })
  reportFrontendError(new Error('private hydration payload'), 'hydration')
  captureRunLogTiming({ durationMs: 640, logBytes: 12, source: 'fetched', trigger: 'page_load' })
  const original = installBrowserDiagnostics({
    release: 'web-original',
    routeName: 'request_changes',
    capture: () => false,
  })
  installations.push(original)
  reportFrontendError(new TypeError('private payload'), 'route')
  original.setRoute('repository_code')
  original.dispose()
  t.mock.timers.tick(60_000)
  const replacement = installBrowserDiagnostics({
    release: 'web-replacement',
    routeName: 'repository_code',
    capture: (event, properties, timestamp) => { captures.push({ event, properties, timestamp }); return true },
  })
  installations.push(replacement)
  replacement.flushPending()

  assert.deepEqual(captures, [{
    event: 'diagnostics:frontend_error',
    properties: {
      error_kind: 'unknown_error',
      error_origin: 'hydration',
      release: 'web-original',
      route_name: 'request_changes',
    },
    timestamp: '2026-10-08T18:00:00.000Z',
  }, {
    event: 'diagnostics:frontend_error',
    properties: {
      error_kind: 'type_error',
      error_origin: 'route',
      release: 'web-original',
      route_name: 'request_changes',
    },
    timestamp: '2026-10-08T18:00:00.000Z',
  }, {
    event: 'runs:log_timing',
    properties: {
      duration_ms: 640,
      log_bytes: 12,
      log_source: 'fetched',
      route_name: 'repository_run',
      trigger: 'page_load',
    },
    timestamp: '2026-10-08T18:00:00.000Z',
  }])
})

test('browser diagnostics have one reporting owner across installations and disposal', (t) => {
  const { browser, installations } = diagnosticBrowser(t)
  const captures: Array<Record<string, number | string | null>> = []
  const options = {
    capture: (_event: string, properties: Record<string, number | string | null>) => {
      captures.push(properties)
      return true
    },
    release: 'web-original',
    routeName: 'request_changes',
  }
  const first = installBrowserDiagnostics(options)
  const second = installBrowserDiagnostics(options)
  installations.push(first, second)
  const rejection = () => {
    const event = new Event('unhandledrejection')
    Object.assign(event, { reason: new TypeError('private failure') })
    browser.dispatchEvent(event)
  }

  rejection()
  assert.equal(captures.length, 1)
  assert.equal(captures[0]?.error_kind, 'type_error')
  second.dispose()
  rejection()
  assert.equal(captures.length, 2)
  first.dispose()
  rejection()
  assert.equal(captures.length, 2)
  const replacement = installBrowserDiagnostics(options)
  installations.push(replacement)
  rejection()
  assert.equal(captures.length, 3)
})

test('marketing CTA clicks carry the current route and are dropped without one', (t) => {
  const { installations } = diagnosticBrowser(t)
  const captures: Array<{ event: string; properties: Record<string, number | string | null> }> = []
  const installed = installBrowserDiagnostics({
    capture: (event, properties) => { captures.push({ event, properties }); return true },
    release: 'web-original',
    routeName: null,
  })
  installations.push(installed)

  captureMarketingCtaClick({ action: 'scroll_install', platform: 'posix' })
  installed.setRoute('home')
  captureMarketingCtaClick({ action: 'copy_install_command', platform: 'windows' })

  assert.deepEqual(captures, [{
    event: 'marketing:cta_click',
    properties: { action: 'copy_install_command', platform: 'windows', route_name: 'home' },
  }])
})

test('frontend errors are reduced to a fixed classification', () => {
  assert.equal(classifyFrontendError(new TypeError('private user text')), 'type_error')
  assert.equal(classifyFrontendError(new Error('https://scope.test/private/path')), 'unknown_error')
  assert.equal(classifyFrontendError('raw rejection value'), 'unknown_error')
  assert.equal(classifyFrontendError(new DOMException('private', 'NotAllowedError')), 'dom_error')
})

test('cancelled work is not reported as a frontend error', (t) => {
  const { browser, installations } = diagnosticBrowser(t)
  const captures: Array<Record<string, number | string | null>> = []
  installations.push(installBrowserDiagnostics({
    capture: (_event, properties) => { captures.push(properties); return true },
    release: 'web-original',
    routeName: 'repository_code',
  }))
  const controller = new AbortController()
  controller.abort()
  const abortReason: unknown = controller.signal.reason
  const rejection = new Event('unhandledrejection')
  Object.assign(rejection, { reason: abortReason })
  browser.dispatchEvent(rejection)
  reportFrontendError(abortReason, 'route')
  reportFrontendError(Object.assign(new Error('stopped'), { name: 'AbortError' }), 'promise')

  assert.deepEqual(captures, [])
})

test('web vitals keep the initial document route and wait for safe identity', () => {
  const captures: Array<{ event: string; properties: Record<string, number | string | null> }> = []
  let ready = false
  const measurements = createDocumentVitalAttribution((event, properties) => {
    if (!ready) return false
    captures.push({ event, properties })
    return true
  })

  measurements.activate('request_changes')
  measurements.report('LCP', 510)
  measurements.report('CLS', 0.03)
  measurements.report('INP', 60)
  measurements.activate('request_changes')
  assert.deepEqual(captures, [])

  ready = true
  measurements.flush()

  assert.deepEqual(captures, [
    {
      event: 'diagnostics:web_vital',
      properties: { metric: 'LCP', route_name: 'request_changes', value: 510 },
    },
    {
      event: 'diagnostics:web_vital',
      properties: { metric: 'CLS', route_name: 'request_changes', value: 0.03 },
    },
    {
      event: 'diagnostics:web_vital',
      properties: { metric: 'INP', route_name: 'request_changes', value: 60 },
    },
  ])
})

function diagnosticBrowser(t: TestContext) {
  const browser = new EventTarget()
  const installations: Array<ReturnType<typeof installBrowserDiagnostics>> = []
  const previousWindow = Object.getOwnPropertyDescriptor(globalThis, 'window')
  Object.defineProperty(globalThis, 'window', { configurable: true, value: browser })
  t.after(() => {
    for (const installation of installations) installation.dispose()
    if (previousWindow) Object.defineProperty(globalThis, 'window', previousWindow)
    else Reflect.deleteProperty(globalThis, 'window')
  })
  return { browser, installations }
}
