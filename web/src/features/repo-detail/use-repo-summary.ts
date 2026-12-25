import { SignInRequiredError } from '../../api/sign-in-required'
import type { RepoLiveState } from '../../api/types'
import { StaleBuildError } from '../../lib/stale-build'
import { useCachedResource } from '../../lib/use-cached-resource'
import { useEffect } from 'react'
import { isRetryableRepoError } from './repo-resource-fetch'
import { repoSummaryResource } from './repo-summary-resource'

const FAILED_REFRESH_RETRY_MS = 2_000

export function useRepoSummary({
  identity,
  load,
  onRejected,
}: {
  identity: string
  load: (signal: AbortSignal) => Promise<RepoLiveState>
  onRejected: () => void
}) {
  const summary = useCachedResource({
    fallbackError: 'Repository refresh is temporarily unavailable.',
    identity,
    load,
    resource: repoSummaryResource,
  })
  const failure = repoSummaryResource.getSnapshot(identity).error
  const { retry } = summary
  useEffect(() => {
    if (failure === null || failure instanceof StaleBuildError) return
    if (!isRetryableRepoError(failure) && !(failure instanceof SignInRequiredError)) {
      onRejected()
      return
    }
    const timer = setTimeout(retry, FAILED_REFRESH_RETRY_MS)
    return () => clearTimeout(timer)
  }, [failure, onRejected, retry])
  return summary.value
}
