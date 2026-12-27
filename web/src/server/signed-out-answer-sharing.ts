import { cliPlatformFor } from '../api/cli-platform'
import { AUTH_STATUS_HEADER } from '../lib/session-retry-fetch'
import { preferredEncoding } from './response-compression'
import { SERVER_FUNCTION_PATH } from './server-function-revalidation'

const LONGEST_WAIT_MS = 500
const LARGEST_ANSWER_BYTES = 4 * 1024 * 1024
const SIGNED_OUT_COOKIE = /^__client_uat(?:_[\w-]+)?=0$/

const HIDDEN_FROM_THE_WORK: Readonly<Record<string, string>> = {
  'accept-encoding': 'replaced by the one encoding the reply would use',
  'accept-language': 'answers are not translated',
  cookie: 'signedOutCookies allows only the marks of being signed out',
  dnt: 'only the analytics proxy reads it',
  priority: 'how soon the browser wants the reply',
  referer: 'the cross-site check reads sec-fetch-site, which must be same-origin here',
  'sec-ch-ua': 'nothing reads the browser version',
  'sec-ch-ua-mobile': 'nothing reads the device size',
  'sec-ch-ua-platform': 'replaced by the platform the install command is chosen for',
  'sec-gpc': 'only the analytics proxy reads it',
  te: 'how the browser may receive a reply',
  'user-agent': 'only read for that platform',
  'x-forwarded-for': 'only the analytics proxy reads an address',
  'x-railway-edge': 'where the reader connected',
  'x-railway-request-id': 'a new ID for every call',
  'x-real-ip': 'only the analytics proxy reads an address',
  'x-request-start': 'when the call reached Railway',
}
const MUST_BE_EQUAL: ReadonlySet<string> = new Set([
  'accept', 'cache-control', 'connection', 'host', 'if-none-match', 'pragma',
  'sec-fetch-dest', 'sec-fetch-mode', 'sec-fetch-site', 'x-forwarded-host', 'x-forwarded-proto', 'x-tsr-serverfn',
])
const SAME_FOR_EVERY_READER: ReadonlySet<string> = new Set([
  'cache-control', 'content-encoding', 'content-length', 'content-type', 'etag', 'vary',
  'x-clerk-auth-reason', AUTH_STATUS_HEADER, 'x-tss-serialized',
])

type FinishedAnswer = { body: Uint8Array<ArrayBuffer> | null; headers: Headers; status: number }
type Group = { abandon: () => void; answer: Promise<FinishedAnswer | null>; begin: () => void; readers: number }
type Turn = { waiting: Group | null }
type Work = (request: Request) => Promise<Response>

export function createSignedOutAnswerSharing({
  largestAnswerBytes = LARGEST_ANSWER_BYTES,
  longestWaitMs = LONGEST_WAIT_MS,
}: { largestAnswerBytes?: number; longestWaitMs?: number } = {}) {
  const turns = new Map<string, Turn>()

  async function inTurn<T>(question: string, turn: Turn, work: () => Promise<T>) {
    try {
      return await work()
    } finally {
      const next = turn.waiting
      turn.waiting = null
      if (next) next.begin()
      else if (turns.get(question) === turn) turns.delete(question)
    }
  }

  function gather(question: string, turn: Turn, work: (signal: AbortSignal) => Promise<Response>): Group {
    const stop = new AbortController()
    let beginIn: (turn: Turn) => void = () => {}
    const begun = new Promise<Turn>((resolve) => { beginIn = resolve })
    const timer = setTimeout(() => {
      const next: Turn = { waiting: null }
      turn.waiting = null
      turns.set(question, next)
      beginIn(next)
    }, longestWaitMs)
    const group: Group = {
      abandon: () => {
        clearTimeout(timer)
        if (turn.waiting === group) turn.waiting = null
        stop.abort()
      },
      answer: begun
        .then((own) => inTurn(question, own, async () => finishedAnswer(await work(stop.signal), largestAnswerBytes)))
        .catch(() => null),
      begin: () => {
        clearTimeout(timer)
        beginIn(turn)
      },
      readers: 0,
    }
    return group
  }

  return async function shareSignedOutAnswer(request: Request, work: Work): Promise<Response> {
    const asked = signedOutQuestion(request)
    if (!asked) return work(request)
    const { question, shown } = asked
    const turn = turns.get(question)
    if (!turn) {
      const first: Turn = { waiting: null }
      turns.set(question, first)
      return inTurn(question, first, () => work(request))
    }
    turn.waiting ??= gather(question, turn, (signal) => work(new Request(request.url, { headers: shown, signal })))
    const answer = await answerFor(request.signal, turn.waiting)
    if (request.signal.aborted) return new Response(null, { status: 499 })
    return answer
      ? new Response(answer.body, { headers: new Headers(answer.headers), status: answer.status })
      : work(request)
  }
}

export const shareSignedOutAnswer = createSignedOutAnswerSharing()

function answerFor(reader: AbortSignal, group: Group) {
  group.readers += 1
  return new Promise<FinishedAnswer | null>((resolve) => {
    const leave = () => {
      group.readers -= 1
      if (group.readers === 0) group.abandon()
      resolve(null)
    }
    if (reader.aborted) leave()
    else reader.addEventListener('abort', leave, { once: true })
    void group.answer.then((answer) => {
      reader.removeEventListener('abort', leave)
      resolve(answer)
    })
  })
}

function signedOutQuestion({ headers, method, url }: Request) {
  const { pathname, searchParams } = new URL(url)
  if (
    method !== 'GET'
    || !pathname.startsWith(SERVER_FUNCTION_PATH)
    || [...searchParams.keys()].some((name) => name !== 'payload')
    || headers.get('sec-fetch-site') !== 'same-origin'
    || !signedOutCookies(headers.get('cookie'))
  ) return null

  const shown = new Headers({
    'accept-encoding': preferredEncoding(headers.get('accept-encoding')) ?? 'identity',
    'sec-ch-ua-platform': cliPlatformFor((name) => headers.get(name)),
  })
  for (const [name, value] of headers) {
    if (MUST_BE_EQUAL.has(name)) shown.set(name, value)
    else if (!Object.hasOwn(HIDDEN_FROM_THE_WORK, name)) return null
  }
  return { question: JSON.stringify([url, [...shown]]), shown }
}

function signedOutCookies(cookies: string | null) {
  return cookies === null || cookies.split(';').every((cookie) => SIGNED_OUT_COOKIE.test(cookie.trim()))
}

async function finishedAnswer(response: Response, largestBytes: number): Promise<FinishedAnswer | null> {
  const { body, headers, status } = response
  if (!sameForEveryReader(response)) {
    await body?.cancel()
    return null
  }
  if (!body) return { body: null, headers, status }
  const chunks: Uint8Array[] = []
  let bytes = 0
  const reader = body.getReader()
  for (;;) {
    const { done, value } = await reader.read()
    if (done) return { body: Buffer.concat(chunks), headers, status }
    bytes += value.byteLength
    if (bytes > largestBytes) {
      await reader.cancel()
      return null
    }
    chunks.push(value)
  }
}

function sameForEveryReader({ headers, status }: Response) {
  return (status === 200 || status === 304)
    && headers.get(AUTH_STATUS_HEADER) === 'signed-out'
    && /^(accept-encoding)?$/i.test(headers.get('vary') ?? '')
    && [...headers.keys()].every((name) => SAME_FOR_EVERY_READER.has(name))
}
