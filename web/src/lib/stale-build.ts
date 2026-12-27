import { getToken } from '@clerk/tanstack-react-start'
import { toast } from 'sonner'
import { SIGN_IN_REQUIRED_HEADER, SignInRequiredError } from '../api/sign-in-required'
import { TEMPORARY_FAILURE_HEADER, TemporaryFailureError } from '../api/temporary-failure'
import { withCutRepliesReplaced } from './cut-reply-fetch'
import { withSessionRetry } from './session-retry-fetch'
import { getCurrentViewerId, sessionReady, whenSessionReady } from './viewer-state'

export const STALE_BUILD_HEADER = 'x-scope-stale-build'

export const STALE_BUILD_MESSAGE = 'Scope was updated. Reload to continue.'

export class StaleBuildError extends Error {
  constructor() {
    super(STALE_BUILD_MESSAGE)
    this.name = 'StaleBuildError'
  }
}

let staleBuild = false

const sendServerFunction = withCutRepliesReplaced(withSessionRetry(
  (input, init) => fetch(input, init),
  { ready: sessionReady, renew: getToken, viewerId: getCurrentViewerId, whenReady: whenSessionReady },
))

export const fetchServerFunction: typeof fetch = async (input, init) => {
  if (staleBuild) throw new StaleBuildError()
  const reads = (init?.method ?? 'GET') === 'GET'
  const response = await sendServerFunction(input, init).catch((error: unknown) => {
    throw reads && error instanceof TypeError ? new TemporaryFailureError(error.message) : error
  })
  if (response.headers.has(SIGN_IN_REQUIRED_HEADER)) {
    await response.body?.cancel()
    throw new SignInRequiredError()
  }
  if (reads && response.headers.has(TEMPORARY_FAILURE_HEADER)) throw new TemporaryFailureError(await response.text())
  if (reads && (response.status === 502 || response.status === 504)) {
    await response.body?.cancel()
    throw new TemporaryFailureError()
  }
  if (!response.headers.has(STALE_BUILD_HEADER)) return response
  await response.body?.cancel()
  staleBuild = true
  toast(STALE_BUILD_MESSAGE, {
    id: STALE_BUILD_HEADER,
    duration: Number.POSITIVE_INFINITY,
    action: { label: 'Reload', onClick: () => window.location.reload() },
  })
  throw new StaleBuildError()
}
