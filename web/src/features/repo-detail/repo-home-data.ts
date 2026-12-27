import type { RepoParams } from '@/api/types'
import { preloadHistoryFeed } from '@/features/history/history-feed'
import { requestQueueIdentity, warmRequestQueue } from '@/features/requests/workspace/request-queue-cache'
import { loadRepoSettingsData } from '@/routes/-repo-settings-actions'
import { loadRepoHome } from '@/routes/-repo-summary-actions'
import { requestQueueLoaders } from '@/routes/-request-workspace-actions'
import { loadRepoRunPage } from '@/routes/-run-history-actions'
import { runsPageResource } from '../runs/runs-page-resource'
import { parseHome, type HomeElement } from './home-layout'
import { homeResource } from './repo-appearance-resources'
import { repoResourceKey } from './repo-resource'
import { fetchRepoResource } from './repo-resource-fetch'
import type { RepoRouteContext } from './repo-route-context'
import { repoSettingsResource } from './repo-settings-resource'
import { preloadRepoFileSummary } from './use-repo-code-resources'

export const standardHome = parseHome('<scope-description/><scope-shortcuts/><scope-requests filter="needs-me"/><scope-updates/><a href="scope:requests">All requests</a><scope-readme/>')

export function homeIdentity(scope: string, view: string) {
  return repoResourceKey(scope, view)
}

export async function loadHomeLayout({ owner, repo }: RepoParams, shared: boolean, signal: AbortSignal) {
  const result = await loadRepoHome({ data: { owner, repo, shared }, signal, fetch: fetchRepoResource })
  if (!result) throw new Error('Home unavailable.')
  return { layout: result.html ? parseHome(result.html) : null }
}

export async function preloadRepoHome(
  params: RepoParams,
  { live: { repo }, scope, view, viewerId }: Pick<RepoRouteContext, 'live' | 'scope' | 'view' | 'viewerId'>,
  { preview, readmeOpen }: { preview: boolean; readmeOpen: boolean },
) {
  if (repo.lifecycle_state !== 'Ready') {
    if (repo.access.actor === 'Owner') {
      await repoSettingsResource.ensure(scope, '', (signal) => loadRepoSettingsData(params, signal))
    }
    return
  }
  const reader = repo.access.view
  const identity = homeIdentity(scope, view)
  const home = preview ? null : await homeResource.ensure(
    identity,
    '',
    (signal) => loadHomeLayout(params, reader !== view, signal),
  ) ?? homeResource.peek(identity)
  const loads: Array<Promise<unknown>> = []
  const files = (loadReadme: boolean) => preloadRepoFileSummary({ loadReadme, params, repo, scope, view })
  const visit = (node: HomeElement | string) => {
    if (typeof node === 'string') return
    switch (node.tag) {
      case 'scope-readme': loads.push(files(readmeOpen)); return
      case 'scope-files':
      case 'scope-shortcuts': loads.push(files(false)); return
      case 'scope-requests':
        if (viewerId !== null || !node.filter) {
          loads.push(warmRequestQueue(requestQueueIdentity(scope, view), String(repo.change_version), requestQueueLoaders(params, view, null)))
        }
        return
      case 'scope-updates': loads.push(preloadHistoryFeed(params, repo, scope, view, 'updates')); return
      case 'scope-runs':
        if (reader === view && repo.access.actor !== 'Public') {
          loads.push(runsPageResource.ensure(scope, '', (signal) => loadRepoRunPage({ data: params, signal })))
        }
        return
    }
    if (!node.tag.startsWith('scope-')) node.children.forEach(visit)
  }
  ;(home?.layout ?? standardHome).forEach(visit)
  await Promise.all(loads)
}
