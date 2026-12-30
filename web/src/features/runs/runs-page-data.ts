import type { RepoParams } from '@/api/types'
import { loadRepoRunPage } from '@/routes/-run-history-actions'
import { runsPageResource, seedGitHubWorkflowRuns } from './runs-page-resource'

export function loadingRunsPage({ owner, repo }: RepoParams, scope: string | null) {
  return async (signal: AbortSignal) => {
    const loaded = await loadRepoRunPage({ data: { owner, repo }, signal })
    if (!signal.aborted && scope && loaded.kind === 'github') {
      seedGitHubWorkflowRuns(scope, loaded.github, loaded.names)
    }
    return loaded
  }
}

export function preloadRunsPage(params: RepoParams, scope: string) {
  return runsPageResource.ensure(scope, '', loadingRunsPage(params, scope))
}
