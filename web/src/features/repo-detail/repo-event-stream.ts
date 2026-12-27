import {
  HttpError,
  InvalidApiResponseError,
  throwApiResponseError,
  validationIssuePath,
} from '../../api/http'
import type { RepoLiveState } from '../../api/types'
import type { ErrorResponse, RepoChangeEvent } from '../../api/types.generated'
import { ErrorResponseValidator, RepoChangeEventValidator } from '../../api/validators.generated'
import { runWhilePageVisible, type PageVisibilityOptions } from '../../lib/page-visibility'

const INITIAL_RECONNECT_DELAY_MS = 2_000
const MAX_RECONNECT_DELAY_MS = 30_000
const SILENT_STREAM_LIMIT_MS = 45_000
const RESYNC_BACKSTOP_MS = 10 * 60_000
const HIDDEN_STREAM_GRACE_MS = 10_000

type RepoStreamParseOutcome =
  | { type: 'event'; event: RepoChangeEvent }
  | { type: 'ignored' }
  | { type: 'stream-error'; error: ErrorResponse }
  | {
      type: 'protocol-error'
      failureClass: 'content-type' | 'json-syntax' | 'schema'
      issuePath?: string
    }

export type RepoStreamEnd = Exclude<
  RepoStreamParseOutcome,
  { type: 'event' } | { type: 'ignored' }
> | { type: 'transport' }

type RepoStreamDiagnostic =
  | {
      type: 'protocol-error'
      failureClass: 'content-type' | 'json-syntax' | 'schema'
      issuePath?: string
    }
  | { type: 'transport'; consecutiveFailures: 3 }

type AuthTokenGetter = (options: { template: string }) => Promise<string | null>
type RepoEventStreamConnection = Pick<
  RepoLiveState,
  'clerk_token_template' | 'event_stream_url'
>
type ConnectRepoStream = (
  onEvent: (event: RepoChangeEvent) => void,
  signal: AbortSignal,
) => Promise<RepoStreamEnd>
type Wait = (milliseconds: number, signal: AbortSignal) => Promise<void>

export async function runRepoEventStream({
  connect,
  onDiagnostic = logRepoStreamDiagnostic,
  onEvent,
  onStopped,
  random = Math.random,
  signal,
  wait = abortableDelay,
}: {
  connect: ConnectRepoStream
  onDiagnostic?: (diagnostic: RepoStreamDiagnostic) => void
  onEvent: (event: RepoChangeEvent) => void
  onStopped: () => void
  random?: () => number
  signal: AbortSignal
  wait?: Wait
}) {
  let reconnectAttempt = 0
  let consecutiveTransportFailures = 0
  let deliveredEvents = 0
  const deliver = (event: RepoChangeEvent) => {
    deliveredEvents += 1
    reconnectAttempt = 0
    consecutiveTransportFailures = 0
    onEvent(event)
  }

  try {
    for (;;) {
      signal.throwIfAborted()
      const deliveredBefore = deliveredEvents
      let outcome: RepoStreamEnd
      try {
        outcome = await connect(deliver, signal)
      } catch {
        outcome = { type: 'transport' }
      }
      signal.throwIfAborted()
      const delivered = deliveredEvents > deliveredBefore
      if (delivered && outcome.type === 'stream-error' && outcome.error.code === 'unauthorized') continue

      if (outcome.type === 'stream-error' && !outcome.error.retryable && outcome.error.code !== 'unauthorized') {
        onStopped()
        return
      }

      if (outcome.type === 'protocol-error') {
        consecutiveTransportFailures = 0
        onDiagnostic(outcome)
      } else if (outcome.type === 'transport') {
        consecutiveTransportFailures += 1
        if (consecutiveTransportFailures === 3) {
          onDiagnostic({ type: 'transport', consecutiveFailures: 3 })
        }
      } else {
        consecutiveTransportFailures = 0
      }

      const milliseconds = reconnectDelay(reconnectAttempt, random())
      reconnectAttempt += 1
      await wait(milliseconds, signal)
    }
  } catch (error) {
    if (signal.aborted) return
    throw error
  }
}

export function runVisibleRepoEventStream({
  connect,
  every = (run, milliseconds) => {
    const timer = window.setInterval(run, milliseconds)
    return () => window.clearInterval(timer)
  },
  onEvent,
  resync,
  visibility = { hiddenGraceMs: HIDDEN_STREAM_GRACE_MS, restartOnOnline: true },
}: {
  connect: ConnectRepoStream
  every?: (run: () => void, milliseconds: number) => () => void
  onEvent: (event: RepoChangeEvent) => void
  resync: () => void
  visibility?: PageVisibilityOptions
}) {
  return runWhilePageVisible(() => {
    const controller = new AbortController()
    const stopBackstop = every(resync, RESYNC_BACKSTOP_MS)
    void runRepoEventStream({ connect, onEvent, onStopped: resync, signal: controller.signal })
    return () => {
      controller.abort()
      stopBackstop()
    }
  }, visibility)
}

export async function streamRepoEvents(
  live: RepoEventStreamConnection,
  getToken: AuthTokenGetter,
  onEvent: (event: RepoChangeEvent) => void,
  signal: AbortSignal,
): Promise<RepoStreamEnd> {
  const token = await getToken({ template: live.clerk_token_template })
  const headers = new Headers()
  if (token) headers.set('authorization', `Bearer ${token}`)
  const init = { headers, signal }
  const response = await fetch(live.event_stream_url, init)
  if (!response.ok) {
    try {
      await throwApiResponseError(response, live.event_stream_url, init)
    } catch (error) {
      if (error instanceof HttpError) {
        return { type: 'stream-error', error: error.response }
      }
      if (error instanceof InvalidApiResponseError) {
        return {
          type: 'protocol-error',
          failureClass: error.failureClass === 'content-type'
            ? 'content-type'
            : error.failureClass === 'schema'
              ? 'schema'
              : 'json-syntax',
          issuePath: error.issuePath,
        }
      }
      throw error
    }
  }
  if (!response.body) return { type: 'transport' }
  if (!isEventStream(response.headers.get('content-type'))) {
    await cancelBody(response.body)
    return { type: 'protocol-error', failureClass: 'content-type' }
  }

  const reader = response.body.getReader()
  try {
    return await readRepoStream(reader, onEvent, signal)
  } catch {
    return { type: 'transport' }
  } finally {
    try {
      await reader.cancel()
    } catch {}
    reader.releaseLock()
  }
}

async function readRepoStream(
  reader: ReadableStreamDefaultReader<Uint8Array>,
  onEvent: (event: RepoChangeEvent) => void,
  signal: AbortSignal,
): Promise<RepoStreamEnd> {
  const decoder = new TextDecoder()
  let buffer = ''
  while (!signal.aborted) {
    const chunk = await readBeforeSilenceLimit(reader)
    if (!chunk || chunk.done) return { type: 'transport' }
    buffer += decoder.decode(chunk.value, { stream: true })
    buffer = normalizeSseLineEndings(buffer)
    const taken = takeSseMessages(buffer)
    buffer = taken.rest
    for (const message of taken.messages) {
      const outcome = parseRepoStreamMessage(message)
      if (outcome.type === 'event') onEvent(outcome.event)
      else if (outcome.type !== 'ignored') return outcome
    }
  }
  return { type: 'transport' }
}

function readBeforeSilenceLimit(reader: ReadableStreamDefaultReader<Uint8Array>) {
  let timeout: ReturnType<typeof setTimeout> | undefined
  const silent = new Promise<null>((resolve) => {
    timeout = setTimeout(() => resolve(null), SILENT_STREAM_LIMIT_MS)
  })
  return Promise.race([reader.read(), silent]).finally(() => clearTimeout(timeout))
}

export function parseRepoStreamMessage(message: string): RepoStreamParseOutcome {
  const lines = message.split('\n')
  let eventName = ''
  const data: string[] = []
  for (const line of lines) {
    if (line.startsWith('event:')) {
      eventName = line.slice('event:'.length).trim()
    } else if (line.startsWith('data:')) {
      data.push(line.slice('data:'.length).trimStart())
    }
  }

  if (eventName !== 'repo-change' && eventName !== 'error') {
    return { type: 'ignored' }
  }
  if (data.length === 0) {
    return { type: 'protocol-error', failureClass: 'schema', issuePath: '/data' }
  }

  let payload: unknown
  try {
    payload = JSON.parse(data.join('\n'))
  } catch {
    return { type: 'protocol-error', failureClass: 'json-syntax', issuePath: '/data' }
  }

  if (eventName === 'repo-change') {
    if (!RepoChangeEventValidator(payload)) {
      return {
        type: 'protocol-error',
        failureClass: 'schema',
        issuePath: validationIssuePath(RepoChangeEventValidator.errors?.[0]),
      }
    }
    return { type: 'event', event: payload }
  }
  if (!ErrorResponseValidator(payload)) {
    return {
      type: 'protocol-error',
      failureClass: 'schema',
      issuePath: validationIssuePath(ErrorResponseValidator.errors?.[0]),
    }
  }
  return { type: 'stream-error', error: payload }
}

export function eventStreamUrlSince(eventStreamUrl: string, sinceUnixMs: number) {
  return `${eventStreamUrl}${eventStreamUrl.includes('?') ? '&' : '?'}since=${sinceUnixMs}`
}

export function syncedThrough({ kind }: RepoChangeEvent) {
  return typeof kind === 'object' && 'Synced' in kind ? kind.Synced.through_unix_ms : null
}

export function reconnectDelay(attempt: number, jitter: number) {
  const exponent = Math.min(Math.max(0, attempt), 4)
  const base = Math.min(
    INITIAL_RECONNECT_DELAY_MS * (2 ** exponent),
    MAX_RECONNECT_DELAY_MS,
  )
  const boundedJitter = Math.min(1, Math.max(0, jitter))
  return Math.min(
    MAX_RECONNECT_DELAY_MS,
    Math.round(base + base * 0.25 * boundedJitter),
  )
}

export function takeSseMessages(buffer: string) {
  const messages: string[] = []
  let rest = buffer
  let separator = rest.indexOf('\n\n')
  while (separator >= 0) {
    messages.push(rest.slice(0, separator))
    rest = rest.slice(separator + 2)
    separator = rest.indexOf('\n\n')
  }
  return { messages, rest }
}

async function cancelBody(body: ReadableStream<Uint8Array>) {
  try {
    await body.cancel()
  } catch {}
}

function isEventStream(contentType: string | null) {
  return contentType?.split(';', 1)[0]?.trim().toLowerCase() === 'text/event-stream'
}

function normalizeSseLineEndings(buffer: string) {
  return buffer.replace(/\r\n/g, '\n').replace(/\r(?!$)/g, '\n')
}

export function abortableDelay(milliseconds: number, signal: AbortSignal) {
  return new Promise<void>((resolve) => {
    if (signal.aborted) {
      resolve()
      return
    }
    const finish = () => {
      window.clearTimeout(timeout)
      signal.removeEventListener('abort', finish)
      resolve()
    }
    const timeout = window.setTimeout(finish, milliseconds)
    signal.addEventListener('abort', finish, { once: true })
  })
}

function logRepoStreamDiagnostic(diagnostic: RepoStreamDiagnostic) {
  console.warn('[scope] repository event stream failure', diagnostic)
}
