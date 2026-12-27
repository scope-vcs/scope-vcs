import { repoViews } from '@/api/repo-views'
import type { ReadableRepoSummary, RepoParams } from '@/api/types'
import { preloadHistoryFeed } from '@/features/history/history-feed'
import { requestQueueIdentity, warmRequestQueue } from '@/features/requests/workspace/request-queue-cache'
import { loadRepoSettingsData } from '@/routes/-repo-settings-actions'
import { loadRepoHome } from '@/routes/-repo-summary-actions'
import { requestQueueLoaders } from '@/routes/-request-workspace-actions'
import { loadRepoGitHubWorkflowRuns } from '@/routes/-run-history-actions'
import { parseHome, type HomeElement } from './home-layout'
import { homeResource, homeRunsResource } from './repo-appearance-resources'
import { repoResourceKey } from './repo-resource'
import { fetchRepoResource } from './repo-resource-fetch'
import type { RepoRouteContext } from './repo-route-context'
import { repoSettingsResource } from './repo-settings-resource'
import { preloadRepoFileSummary } from './use-repo-code-resources'

const standardHome = parseHome(`
  <nav style="gap:8px;font-size:14px">
    <a href="scope:requests" style="padding:10px;font-weight:600;color:var(--accent);background-color:var(--accent);border-radius:6px">Review</a>
    <a href="scope:code" style="padding:10px">Files</a>
    <a href="scope:updates" style="padding:10px">Updates</a>
    <a href="scope:runs" style="padding:10px">Runs</a>
  </nav>
  <scope-requests limit="5"/>
  <scope-runs limit="4"/>
`)

export function standardLayout(readmeOpen: boolean) {
  return readmeOpen ? [...standardHome, { tag: 'scope-readme', children: [] }] : standardHome
}

export function canShowHomeRuns(repo: ReadableRepoSummary, view: string) {
  return repo.access.actor !== 'Public' && view === repo.access.view && view === repoViews(repo).full
}

export function loadHomeRuns(params: RepoParams, signal: AbortSignal) {
  return loadRepoGitHubWorkflowRuns({ data: params, signal, fetch: fetchRepoResource })
}

export function peaksVersion(repo: ReadableRepoSummary, view: string) {
  return repo.id === 'adamblumoff/scope-vcs' && repo.access.actor === 'Owner' && view === repo.access.view
    ? String(repo.content_version) : null
}

export function homeIdentity(scope: string, view: string) {
  return repoResourceKey(scope, view)
}

export async function loadHomeLayout({ owner, repo }: RepoParams, shared: boolean, signal: AbortSignal) {
  const result = await loadRepoHome({ data: { owner, repo, shared }, signal, fetch: fetchRepoResource })
  if (!result) throw new Error('Home unavailable.')
  return { layout: result.html ? parseHome(result.html) : null, dailyMerges: result.daily_merges }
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
    return false
  }
  const reader = repo.access.view
  const identity = homeIdentity(scope, view)
  const home = preview ? null : await homeResource.ensure(
    identity,
    peaksVersion(repo, view) ?? '',
    (signal) => loadHomeLayout(params, reader !== view, signal),
  ) ?? homeResource.peek(identity)
  const loads: Array<Promise<unknown>> = []
  const files = (loadReadme: boolean) => preloadRepoFileSummary({ loadReadme, params, repo, scope, view })
  const requests = () => warmRequestQueue(requestQueueIdentity(scope, view), String(repo.change_version), requestQueueLoaders(params, view, null))
  if (home?.dailyMerges) {
    await requests()
    return false
  }
  let linksToCode = false
  const visit = (node: HomeElement | string) => {
    if (typeof node === 'string') return
    if (node.destination === 'code') linksToCode = true
    switch (node.tag) {
      case 'scope-readme': loads.push(files(readmeOpen)); return
      case 'scope-files':
      case 'scope-shortcuts': loads.push(files(false)); return
      case 'scope-requests':
        if (viewerId !== null || !node.filter) loads.push(requests())
        return
      case 'scope-updates': loads.push(preloadHistoryFeed(params, repo, scope, view, 'updates')); return
      case 'scope-runs':
        if (canShowHomeRuns(repo, view)) {
          loads.push(homeRunsResource.ensure(scope, '', (signal) => loadHomeRuns(params, signal)))
        }
        return
    }
    if (!node.tag.startsWith('scope-')) node.children.forEach(visit)
  }
  ;(home?.layout ?? standardLayout(readmeOpen)).forEach(visit)
  await Promise.all(loads)
  return linksToCode
}
