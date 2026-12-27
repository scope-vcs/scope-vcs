import type { RepoParams } from '@/api/types'
import { RepoContentError } from '@/components/repo-content-error'
import { preloadRepoHome } from '@/features/repo-detail/repo-home-data'
import { RepoHomePage } from '@/features/repo-detail/repo-home-page'
import { useRepoLayout } from '@/features/repo-detail/repo-layout-context'
import { loadRepoRouteContext } from '@/features/repo-detail/repo-route-context'
import { RepositoryCodePending } from '@/features/repo-detail/repository-code-pending'
import { RouteData, settleRouteData } from '@/lib/route-data'
import { createFileRoute, useLocation } from '@tanstack/react-router'
import { setRepoGitHubMainSync } from './-github-import-actions'
import { loadRepoSettingsData } from './-repo-settings-actions'

const importActions = {
  loadSettings: loadRepoSettingsData,
  retryImport: (params: RepoParams) => setRepoGitHubMainSync({ data: { ...params, enabled: true } }),
}

export const Route = createFileRoute('/$owner/$repo/_code/')({
  validateSearch: (search: Record<string, unknown>): { preview?: string } => ({
    preview: search.preview === 'home' ? 'home' : undefined,
  }),
  loaderDeps: ({ search }) => ({ preview: search.preview, view: search.view }),
  loader: async ({ deps, location, params }) => {
    const repoParams = { owner: params.owner, repo: params.repo }
    const context = await loadRepoRouteContext(repoParams, deps.view).catch(() => null)
    if (!context) return null
    const readmeOpen = Boolean(location.hash)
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
  const params = Route.useParams()
  const { repo } = useRepoLayout()
  const { preview } = Route.useSearch()
  return <RepoHomePage importActions={importActions} preview={preview === 'home'} params={params} repo={repo} />
}
