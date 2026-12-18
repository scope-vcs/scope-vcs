import { RepoContentError } from '@/components/repo-content-error'
import { RepoCodePage } from '@/features/repo-detail/repo-code-page'
import { useRepoLayout } from '@/features/repo-detail/repo-layout-context'
import { RepositoryCodePending } from '@/features/repo-detail/repository-code-pending'
import { preloadLatestActivity } from '@/features/repo-detail/repository-latest-activity'
import { preloadVersionStrip } from '@/features/repo-detail/repository-version-strip'
import { loadRepoRouteContext } from '@/features/repo-detail/repo-route-context'
import { preloadRepoLanguages } from '@/features/repo-detail/use-repo-languages'
import {
  parseRepositoryVersionSearch,
  repositoryVersion,
  type RepositoryVersionSearch,
} from '@/features/repo-detail/repository-version'
import { preloadRepoCode, useRepoCodeResources } from '@/features/repo-detail/use-repo-code-resources'
import { RouteData, settleRouteData } from '@/lib/route-data'
import {
  displayRouteFilePath,
  parseRouteFileSearch,
} from '@/lib/route-file'
import { createFileRoute, useNavigate } from '@tanstack/react-router'
import { useCallback, useMemo } from 'react'

type RepoCodeSearch = RepositoryVersionSearch & { file?: string }

function parseRepoCodeSearch(search: Record<string, unknown>): RepoCodeSearch {
  return { ...parseRepositoryVersionSearch(search), file: parseRouteFileSearch(search.file) }
}

export const Route = createFileRoute('/$owner/$repo/_code/code')({
  validateSearch: parseRepoCodeSearch,
  loaderDeps: ({ search }) => ({ request: search.request, update: search.update, view: search.view }),
  loader: async ({ deps, location, params }) => {
    const repoParams = { owner: params.owner, repo: params.repo }
    const context = await loadRepoRouteContext(repoParams, deps.view).catch(() => null)
    if (!context) return null
    const { live: { repo }, scope, view, viewerId } = context
    const version = repositoryVersion({ request: deps.request, update: deps.update })
    const main = version.kind === 'main'
    const file = parseRepoCodeSearch(location.search).file ?? null
    const loaded = await settleRouteData(context, [
      preloadRepoCode({
        file,
        loadFile: true,
        params: repoParams,
        repo,
        scope,
        version,
        view,
      }),
      main ? preloadRepoLanguages(repoParams, repo, scope, view) : null,
      main ? preloadLatestActivity(repoParams, repo, scope, view) : null,
      preloadVersionStrip(repoParams, version, scope, view, viewerId),
    ])
    return { ...loaded, file }
  },
  errorComponent: RepoContentError,
  pendingComponent: RepositoryCodePending,
  component: RepoCodeRoute,
})

function RepoCodeRoute() {
  const loaded = Route.useLoaderData()
  const file = Route.useSearch({ select: (search) => search.file ?? null })
  return <RouteData loaded={loaded?.file === file ? loaded : null}><RepoCode /></RouteData>
}

function RepoCode() {
  const params = Route.useParams()
  const { repo } = useRepoLayout()
  const search = Route.useSearch()
  const navigate = useNavigate({ from: Route.fullPath })
  const { request, update } = search
  const version = useMemo(() => repositoryVersion({ request, update }), [request, update])
  const code = useRepoCodeResources({
    file: search.file ?? null,
    params,
    repo,
    version,
  })
  const selectedPath = code.selectedPath
  const selectFile = useCallback((path: string) => {
    const nextPath = displayRouteFilePath(path)
    if (nextPath === selectedPath) return
    void navigate({
      resetScroll: false,
      search: (current) => ({ ...current, file: nextPath }),
    })
  }, [navigate, selectedPath])

  return (
    <RepoCodePage
      {...code}
      onSelectFilePath={selectFile}
      params={params}
      repo={repo}
      version={version}
    />
  )
}
