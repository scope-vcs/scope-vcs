import type { ReadableRepoSummary, RepoParams } from '@/api/types'
import { SectionRow, SectionRows } from '@/components/section-rows'
import { displayRouteFilePath } from '@/lib/route-file'
import { useCachedResource } from '@/lib/use-cached-resource'
import {
  loadRepositoryDependencies,
  loadRepositoryDependencyClosure,
  loadRepositoryDependencyProjections,
} from '@/routes/-repo-dependency-actions'
import { useAuth } from '@clerk/tanstack-react-start'
import { useNavigate } from '@tanstack/react-router'
import { Network } from 'lucide-react'
import { useCallback } from 'react'
import { useRepoViews } from './repo-layout-context'
import { DependencyCheckDetailsBody } from './repository-dependency-check-view'
import { RepositoryDependencyClosureMatrix } from './repository-dependency-closure-matrix'
import { closurePresentation, type ClosurePresentation } from './repository-dependency-closure-model'
import {
  repositoryDependencyClosureIdentity,
  repositoryDependencyClosureResource,
  repositoryDependencyProjectionsIdentity,
  repositoryDependencyProjectionsResource,
} from './repository-dependency-map-resources'
import { RepositoryDependencyProjections } from './repository-dependency-projections'
import { projectionsPresentation, type ProjectionsPresentation } from './repository-dependency-projections-model'
import { RepositoryDependencyWhatIf } from './repository-dependency-what-if'
import { dependencyCheckPresentation, type DependencyCheckPresentation } from './repository-dependency-model'
import {
  repositoryDependencyIdentity,
  repositoryDependencyResource,
} from './repository-dependency-resource'
import { viewingAsSearch } from './viewing-as'

export function RepositoryDependencySection({ params, repo }: { params: RepoParams; repo: ReadableRepoSummary }) {
  const presentation = useRepositoryDependencyCheck({ params, repo })
  const closure = useRepositoryDependencyClosure({ params, repo })
  const reader = useDependencyReaderIdentity(repo)
  const projections = useRepositoryDependencyProjections({ params, repo })
  const views = useRepoViews()
  const navigate = useNavigate()
  const fullView = views.full
  const showsCheck = presentation.kind !== 'hidden'
  if (fullView === null || closure === null || projections === null) return null
  if (!showsCheck && closure.kind !== 'matrix' && projections.kind !== 'views') return null

  const openFile = (path: string) => void navigate({
    params,
    search: { file: displayRouteFilePath(path), ...viewingAsSearch(fullView, repo.access.view) },
    to: '/$owner/$repo/code',
  })

  return (
    <SectionRows>
      <SectionRow
        description="Finds JS/TS files that import files some of their readers can't see."
        icon={<Network className="size-4" />}
        id="dependency-check"
        title="Dependency check"
      >
        {showsCheck && (
          <p className="flex flex-wrap items-baseline gap-x-3 text-sm text-warning-strong">
            <span>{presentation.label}</span>
            {presentation.kind === 'leak' && <span className="text-xs text-muted-foreground">{presentation.meta}</span>}
          </p>
        )}
        {showsCheck && presentation.details && (
          <div className="mt-3 text-xs">
            <DependencyCheckDetailsBody details={presentation.details} onSelectFilePath={openFile} views={views} />
          </div>
        )}
        <RepositoryDependencyClosureMatrix onSelectFilePath={openFile} presentation={closure} views={views} />
        {closure.kind === 'matrix' && (
          <RepositoryDependencyWhatIf
            matrix={closure.matrix}
            onSelectFilePath={openFile}
            params={params}
            repo={repo}
            viewerId={reader?.viewerId ?? null}
            views={views}
          />
        )}
        <RepositoryDependencyProjections onSelectFilePath={openFile} presentation={projections} />
      </SectionRow>
    </SectionRows>
  )
}

function useDependencyReaderIdentity(repo: ReadableRepoSummary) {
  const { isLoaded, userId } = useAuth()
  const views = useRepoViews()
  const readsFullView = views.full !== null && views.mayRead(repo.access.view, views.full)
  return isLoaded && repo.lifecycle_state === 'Ready' && readsFullView
    ? { viewerId: userId ?? null }
    : null
}

function useRepositoryDependencyCheck({
  params,
  repo,
}: {
  params: RepoParams
  repo: ReadableRepoSummary
}): DependencyCheckPresentation {
  const reader = useDependencyReaderIdentity(repo)
  const { owner, repo: repoName } = params
  const identity = reader ? repositoryDependencyIdentity(repo, reader.viewerId) : null
  const load = useCallback((signal: AbortSignal) => loadRepositoryDependencies({
    data: { owner, repo: repoName },
    signal,
  }), [owner, repoName])
  const resource = useCachedResource({
    fallbackError: 'Dependency check unavailable.',
    identity,
    load,
    resource: repositoryDependencyResource,
    version: String(repo.content_version),
  })

  if (!identity) return { kind: 'hidden' }
  return dependencyCheckPresentation({
    refreshError: resource.error,
    refreshing: resource.refreshing,
    response: resource.value,
  })
}

function useRepositoryDependencyClosure({
  params,
  repo,
}: {
  params: RepoParams
  repo: ReadableRepoSummary
}): ClosurePresentation | null {
  const reader = useDependencyReaderIdentity(repo)
  const { owner, repo: repoName } = params
  const identity = reader ? repositoryDependencyClosureIdentity(repo, reader.viewerId) : null
  const load = useCallback((signal: AbortSignal) => loadRepositoryDependencyClosure({
    data: { owner, repo: repoName },
    signal,
  }), [owner, repoName])
  const resource = useCachedResource({
    fallbackError: 'View dependency map unavailable.',
    identity,
    load,
    resource: repositoryDependencyClosureResource,
    version: String(repo.content_version),
  })

  if (!identity) return null
  return closurePresentation({
    refreshError: resource.error,
    refreshing: resource.refreshing,
    response: resource.value,
  })
}

function useRepositoryDependencyProjections({
  params,
  repo,
}: {
  params: RepoParams
  repo: ReadableRepoSummary
}): ProjectionsPresentation | null {
  const reader = useDependencyReaderIdentity(repo)
  const { owner, repo: repoName } = params
  const identity = reader ? repositoryDependencyProjectionsIdentity(repo, reader.viewerId) : null
  const load = useCallback((signal: AbortSignal) => loadRepositoryDependencyProjections({
    data: { owner, repo: repoName },
    signal,
  }), [owner, repoName])
  const resource = useCachedResource({
    fallbackError: 'View import resolution unavailable.',
    identity,
    load,
    resource: repositoryDependencyProjectionsResource,
    version: String(repo.content_version),
  })

  if (!identity) return null
  return projectionsPresentation({
    refreshError: resource.error,
    refreshing: resource.refreshing,
    response: resource.value,
  })
}
