import { useState } from 'react'
import { repoResourceScopeOwner } from '@/features/repo-detail/repo-resource-scope'
import { canSetUp, preloadSharing, ShareProject } from '@/features/onboarding/share-project'
import { useViewingAs } from '@/features/repo-detail/use-viewing-as'
import type { RepoParams } from '@/api/types'
import { RepoContentError } from '@/components/repo-content-error'
import { preloadRepoHome } from '@/features/repo-detail/repo-home-data'
import { RepoHomePage } from '@/features/repo-detail/repo-home-page'
import { useRepoLayout, useRepoScope } from '@/features/repo-detail/repo-layout-context'
import { loadRepoRouteContext } from '@/features/repo-detail/repo-route-context'
import { RepositoryCodePending } from '@/features/repo-detail/repository-code-pending'
import { RouteData, settleRouteData } from '@/lib/route-data'
import { createFileRoute, useLocation } from '@tanstack/react-router'
import { setRepoGitHubMainSync } from './-github-import-actions'
import { loadRepoSettingsData } from './-repo-settings-actions'

const importActions = {
  loadSettings: loadRepoSettingsData,
  retryImport: (params: RepoParams, trustTools?: boolean) => setRepoGitHubMainSync({ data: { ...params, enabled: true, preserve_agent_tools: trustTools } }),
}

export const Route = createFileRoute('/$owner/$repo/_code/')({
  validateSearch: (search: Record<string, unknown>): { preview?: string; setup?: 'share' } => ({
    setup: search.setup === 'share' ? 'share' : undefined,
    preview: search.preview === 'home' ? 'home' : undefined,
  }),
  loaderDeps: ({ search }) => ({ setup: search.setup, preview: search.preview, view: search.view }),
  loader: async ({ deps, location, params }) => {
    const repoParams = { owner: params.owner, repo: params.repo }
    const context = await loadRepoRouteContext(repoParams, deps.view).catch(() => null)
    if (!context) return null
    const readmeOpen = Boolean(location.hash)
    if (deps.setup && context.live.repo.lifecycle_state === 'Ready' && canSetUp(context.live.repo, context.view)) {
      return { ...await settleRouteData(context, [preloadSharing(repoParams, context)]), readmeOpen }
    }
    const loaded = await settleRouteData(context, [preloadRepoHome(repoParams, context, {
      preview: deps.preview === 'home',
      readmeOpen,
    })])
    return { ...loaded, readmeOpen }
  },
  errorComponent: RepoContentError,
  pendingComponent: RepositoryCodePending,
  component: RepoHomeRoute,
})

function RepoHomeRoute() {
  const loaded = Route.useLoaderData()
  const hash = useLocation({ select: (location) => location.hash })
  return <RouteData loaded={!hash || loaded?.readmeOpen ? loaded : null}><RepoHome /></RouteData>
}

function RepoHome() {
  const { repo } = useRepoLayout()
  const scope = useRepoScope(repo)
  return <RepoSetup key={scope && repoResourceScopeOwner(scope)} />
}

function RepoSetup() {
  const params = Route.useParams()
  const { repo } = useRepoLayout()
  const [paths, onChange] = useState(new Map<string, string>())
  const { preview, setup } = Route.useSearch()
  const { view } = useViewingAs()
  const scope = useRepoScope(repo)
  if (setup && repo.lifecycle_state === 'Ready' && canSetUp(repo, view)) {
    return <ShareProject key={scope} params={params} imported={paths} />
  }
  return <RepoHomePage importActions={setup ? { ...importActions, draft: { paths, onChange } } : importActions} preview={preview === 'home'} params={params} repo={repo} />
}
