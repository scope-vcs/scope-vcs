import type { ReadableRepoSummary, RepoParams } from '@/api/types'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { displayRouteFilePath } from '@/lib/route-file'
import { useCachedResource } from '@/lib/use-cached-resource'
import { cn } from '@/lib/utils'
import {
  loadRepositoryDependencyFile,
  loadRepositoryViewDependencyFile,
} from '@/routes/-repo-dependency-actions'
import { useAuth } from '@clerk/tanstack-react-start'
import { Network } from 'lucide-react'
import { useCallback, useId, useState } from 'react'
import { useRepoViews } from './repo-layout-context'
import {
  dependencyResourceKey,
  repositoryDependencyFileResource,
  repositoryViewDependencyFileIdentity,
  repositoryViewDependencyFileResource,
} from './repository-dependency-map-resources'
import {
  fileDependencyCounts,
  fileDependencyPresentation,
  viewFileDependencyPresentation,
  type FileDependencyMap,
  type FileDependencyNeighbor,
  type FileDependencyPresentation,
} from './repository-file-dependencies-model'
import {
  FileLink,
  FileReachabilityDetail,
  FileReachabilityHeader,
  useRepositoryFileReachability,
  type RepositoryFileReachability,
} from './repository-file-reachability'
import type { RepositoryVersion } from './repository-version'
import { useViewingAs } from './use-viewing-as'

export type RepositoryFileDependencies = {
  open: boolean
  panelId: string
  path: string
  presentation: FileDependencyPresentation
  reachability: RepositoryFileReachability | null
  retry: () => void
  toggle: () => void
}

export function useRepositoryFileDependencies({
  params,
  repo,
  selectedPath,
  version,
}: {
  params: RepoParams
  repo: ReadableRepoSummary
  selectedPath: string | null
  version: RepositoryVersion
}): RepositoryFileDependencies | null {
  const [open, setOpen] = useState(false)
  const panelId = useId()
  const { isLoaded, userId } = useAuth()
  const views = useRepoViews()
  const { view } = useViewingAs()
  const path = selectedPath === null ? null : displayRouteFilePath(selectedPath)
  const viewerId = userId ?? null
  const onMain = isLoaded && path !== null && version.kind === 'main' && repo.lifecycle_state === 'Ready'
  const fullView = views.full !== null && view === views.full && views.mayRead(repo.access.view, views.full)
  const fullIdentity = onMain && fullView ? dependencyResourceKey(repo, viewerId, path) : null
  const viewIdentity = onMain && !fullView ? repositoryViewDependencyFileIdentity(repo, viewerId, view, path) : null
  const { owner, repo: repoName } = params
  const loadFull = useCallback((signal: AbortSignal) => {
    if (!path) throw new Error('No file selected.')
    return loadRepositoryDependencyFile({ data: { owner, path, repo: repoName }, signal })
  }, [owner, path, repoName])
  const loadView = useCallback((signal: AbortSignal) => {
    if (!path) throw new Error('No file selected.')
    return loadRepositoryViewDependencyFile({ data: { owner, path, repo: repoName, view }, signal })
  }, [owner, path, repoName, view])
  const full = useCachedResource({
    enabled: open,
    fallbackError: 'Dependencies unavailable.',
    identity: fullIdentity,
    load: loadFull,
    resource: repositoryDependencyFileResource,
    version: String(repo.content_version),
  })
  const scoped = useCachedResource({
    enabled: open,
    fallbackError: 'Dependencies unavailable.',
    identity: viewIdentity,
    load: loadView,
    resource: repositoryViewDependencyFileResource,
    version: String(repo.content_version),
  })
  const reachability = useRepositoryFileReachability({
    enabled: open && fullIdentity !== null,
    params,
    path,
    repo,
    viewerId,
  })
  const toggle = useCallback(() => setOpen((current) => !current), [])

  if (!path) return null
  if (fullIdentity) {
    return {
      open,
      panelId,
      path,
      presentation: fileDependencyPresentation({
        refreshError: full.error,
        refreshing: full.refreshing,
        response: full.value,
      }),
      reachability,
      retry: full.retry,
      toggle,
    }
  }
  if (!viewIdentity) return null
  return {
    open,
    panelId,
    path,
    presentation: viewFileDependencyPresentation({
      refreshError: scoped.error,
      refreshing: scoped.refreshing,
      result: scoped.value,
    }),
    reachability: null,
    retry: scoped.retry,
    toggle,
  }
}

export function RepositoryFileDependenciesToggle({ dependencies }: { dependencies: RepositoryFileDependencies }) {
  const counts = fileDependencyCounts(dependencies.presentation)
  return (
    <button
      aria-controls={dependencies.open ? dependencies.panelId : undefined}
      aria-expanded={dependencies.open}
      className={cn(
        'flex min-h-8 min-w-8 items-center justify-center gap-1.5 rounded px-1.5 hover:bg-muted hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring',
        dependencies.open && 'bg-muted text-foreground',
      )}
      onClick={dependencies.toggle}
      title={counts ? `Imports ${counts.imports}, imported by ${counts.importedBy}` : 'Dependencies'}
      type="button"
    >
      <Network aria-hidden="true" className="size-3.5" />
      <span className="max-sm:sr-only">Dependencies</span>
      {counts && (
        <span className="tabular-nums max-sm:sr-only">
          <span aria-hidden="true">{counts.imports}/{counts.importedBy}</span>
          <span className="sr-only">: imports {counts.imports}, imported by {counts.importedBy}</span>
        </span>
      )}
    </button>
  )
}

export function RepositoryFileDependenciesPanel({
  dependencies,
  onSelectFilePath,
}: {
  dependencies: RepositoryFileDependencies
  onSelectFilePath: (path: string) => void
}) {
  if (!dependencies.open) return null
  const { presentation } = dependencies
  return (
    <section
      aria-label={`Dependencies of ${dependencies.path}`}
      className="max-h-[45%] shrink-0 overflow-auto border-b border-border bg-muted/25 px-4 py-3 text-xs"
      id={dependencies.panelId}
    >
      {presentation.kind === 'map' ? (
        <DependencyMap
          map={presentation.map}
          onSelectFilePath={onSelectFilePath}
          reachability={dependencies.reachability}
        />
      ) : presentation.kind === 'loading' ? (
        <p className="text-muted-foreground">Loading dependencies…</p>
      ) : (
        <div className="flex flex-wrap items-center gap-3">
          <p className={presentation.tone === 'error' ? 'text-danger-strong' : 'text-muted-foreground'}>{presentation.label}</p>
          {presentation.tone === 'error' && (
            <Button onClick={dependencies.retry} size="sm" type="button" variant="secondary">Retry</Button>
          )}
        </div>
      )}
    </section>
  )
}

function DependencyMap({
  map,
  onSelectFilePath,
  reachability,
}: {
  map: FileDependencyMap
  onSelectFilePath: (path: string) => void
  reachability: RepositoryFileReachability | null
}) {
  return (
    <>
      <div className="flex flex-wrap items-center gap-2">
        <Badge variant={map.coverage.analyzed ? 'neutral' : 'warning'}>{map.coverage.label}</Badge>
        {map.meta && <span className="text-muted-foreground">{map.meta}</span>}
        {reachability && <FileReachabilityHeader reachability={reachability} />}
      </div>
      {reachability && <FileReachabilityDetail onSelectFilePath={onSelectFilePath} reachability={reachability} />}
      <div className="mt-3 grid gap-x-8 gap-y-5 md:grid-cols-3">
        <NeighborList
          empty={map.emptyImports}
          neighbors={map.imports}
          onSelectFilePath={onSelectFilePath}
          title="Imports"
        />
        <NeighborList
          empty={map.emptyImportedBy}
          neighbors={map.importedBy}
          onSelectFilePath={onSelectFilePath}
          title="Imported by"
        />
        <div className="min-w-0">
          <h3 className="font-medium text-foreground">Blast radius</h3>
          <p className="mt-1 text-muted-foreground">{map.blastRadius.note}</p>
          {map.blastRadius.groups.map((group) => (
            <div className="mt-2" key={group.depth}>
              <p className="text-muted-foreground">{group.label}</p>
              <ul aria-label={`Affected files at ${group.label.toLowerCase()}`}>
                {group.files.map((file) => (
                  <li className="py-0.5" key={file.key}>
                    <FileLink onSelectFilePath={onSelectFilePath} path={file.key} />
                    {file.inferred && <span className="ml-2 text-muted-foreground">inferred</span>}
                  </li>
                ))}
              </ul>
            </div>
          ))}
        </div>
      </div>
      {map.gaps.length > 0 && (
        <div className="mt-4">
          <h3 className="font-medium text-foreground">Coverage gaps</h3>
          <ul className="mt-1">
            {map.gaps.map((gap) => (
              <li className="border-t border-border py-1.5 text-muted-foreground" key={`${gap.path}\0${gap.reason}`}>
                <span className="mr-2 font-medium text-foreground">{gap.path === '.' ? 'Repository' : 'This file'}</span>
                {gap.reason}
              </li>
            ))}
          </ul>
        </div>
      )}
    </>
  )
}

function NeighborList({
  empty,
  neighbors,
  onSelectFilePath,
  title,
}: {
  empty: string
  neighbors: FileDependencyNeighbor[]
  onSelectFilePath: (path: string) => void
  title: string
}) {
  return (
    <div className="min-w-0">
      <h3 className="font-medium text-foreground">
        {title} <span className="font-normal tabular-nums text-muted-foreground">{neighbors.length}</span>
      </h3>
      {neighbors.length === 0 ? (
        <p className="mt-1 text-muted-foreground">{empty}</p>
      ) : (
        <ul aria-label={title} className="mt-1">
          {neighbors.map((neighbor) => (
            <li className="flex min-w-0 flex-wrap items-baseline gap-x-2 py-0.5" key={`${neighbor.kind}\0${neighbor.key}`}>
              {neighbor.kind === 'File' ? (
                <FileLink onSelectFilePath={onSelectFilePath} path={neighbor.key} />
              ) : (
                <>
                  <span className="min-w-0 break-all font-mono text-foreground">{neighbor.key}</span>
                  <Badge variant={neighbor.kind === 'Package' ? 'neutral' : 'info'}>{neighbor.kind}</Badge>
                </>
              )}
              <span className="text-muted-foreground">
                {neighbor.edges}{neighbor.inferred && ', inferred'}
              </span>
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}
