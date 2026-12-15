import { RepoContentError } from '@/components/repo-content-error'
import { RepoCodePage } from '@/features/repo-detail/repo-code-page'
import { useRepoLayout } from '@/features/repo-detail/repo-layout-context'
import { RepositoryCodePending } from '@/features/repo-detail/repository-code-pending'
import {
  parseRepositoryVersionSearch,
  repositoryVersion,
  type RepositoryVersion,
  type RepositoryVersionSearch,
} from '@/features/repo-detail/repository-version'
import { useRepoCodeResources } from '@/features/repo-detail/use-repo-code-resources'
import {
  displayRouteFilePath,
  parseRouteFileSearch,
} from '@/lib/route-file'
import { createFileRoute, useNavigate } from '@tanstack/react-router'
import { useCallback, useMemo, useState } from 'react'

type RepoCodeSearch = RepositoryVersionSearch & { file?: string }

function parseRepoCodeSearch(search: Record<string, unknown>): RepoCodeSearch {
  return { ...parseRepositoryVersionSearch(search), file: parseRouteFileSearch(search.file) }
}

export const Route = createFileRoute('/$owner/$repo/_code/code')({
  validateSearch: parseRepoCodeSearch,
  errorComponent: RepoContentError,
  pendingComponent: RepositoryCodePending,
  component: RepoCodeRoute,
})

function RepoCodeRoute() {
  const params = Route.useParams()
  const { repo } = useRepoLayout()
  const search = Route.useSearch()
  const navigate = useNavigate({ from: Route.fullPath })
  const { request, update } = search
  const version = useMemo(() => repositoryVersion({ request, update }), [request, update])
  const [optimistic, setOptimistic] = useState<{
    fromFile: string | undefined
    fromVersion: RepositoryVersion
    toFile: string
  } | null>(null)
  const effectiveFile = optimistic && optimistic.fromFile === search.file && optimistic.fromVersion === version
    ? optimistic.toFile
    : (search.file ?? null)
  const code = useRepoCodeResources({
    file: effectiveFile,
    params,
    repo,
    version,
  })
  const { selectedPath, startFileLoad } = code
  const selectFile = useCallback((path: string) => {
    const nextPath = displayRouteFilePath(path)
    if (nextPath === selectedPath) return
    startFileLoad(nextPath)
    setOptimistic({ fromFile: search.file, fromVersion: version, toFile: nextPath })
    void navigate({
      resetScroll: false,
      search: (current) => ({ ...current, file: nextPath }),
    }).finally(() => {
      setOptimistic((current) =>
        current?.toFile === nextPath && current.fromFile === search.file && current.fromVersion === version
          ? null
          : current,
      )
    })
  }, [navigate, search.file, selectedPath, startFileLoad, version])

  return (
    <RepoCodePage
      {...code}
      onPrefetchFilePath={startFileLoad}
      onSelectFilePath={selectFile}
      params={params}
      repo={repo}
      version={version}
    />
  )
}
