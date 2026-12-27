import { HttpError, InvalidApiResponseError } from '../../api/http'
import { SignInNotRenewedError } from '../../api/sign-in-required'
import { TemporaryFailureError } from '../../api/temporary-failure'
import { fetchServerFunction, StaleBuildError } from '../../lib/stale-build'

export class RepoResourceUnavailable extends Error {}

export function isRetryableRepoError(error: unknown) {
  if (error instanceof HttpError) return error.response.retryable
  if (error instanceof InvalidApiResponseError) return error.status >= 500
  return error instanceof RepoResourceUnavailable || error instanceof TemporaryFailureError || error instanceof SignInNotRenewedError || error instanceof TypeError
}

export const fetchRepoResource: typeof fetch = async (input, init) => {
  const response = await fetchServerFunction(input, init)
  if (response.status >= 500) {
    await response.body?.cancel()
    throw new RepoResourceUnavailable('Repository refresh is temporarily unavailable.')
  }
  return response
}

export function discardOnRefreshError(error: unknown) {
  return !(error instanceof StaleBuildError || isRetryableRepoError(error))
}
