import type { ReadableRepoSummary, RepoParams } from '@/api/types'
import type { RepositoryReachabilityProfile } from '@/api/types.generated'
import { Badge, type BadgeVariant } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { useCachedResource } from '@/lib/use-cached-resource'
import { loadRepositoryDependencyReachability } from '@/routes/-repo-dependency-actions'
import { Fragment, useCallback, useState, type ReactNode } from 'react'
import { cn } from '@/lib/utils'
import {
  dependencyResourceKey,
  repositoryDependencyReachabilityResource,
} from './repository-dependency-map-resources'
import {
  fileReachabilityPresentation,
  reachabilityProfiles,
  type FileReachability,
} from './repository-file-dependencies-model'

export type RepositoryFileReachability = {
  presentation: FileReachability | null
  profile: RepositoryReachabilityProfile
  retry: () => void
  selectProfile: (profile: RepositoryReachabilityProfile) => void
}

const statusVariants: Record<Extract<FileReachability, { kind: 'entry' }>['status'], BadgeVariant> = {
  NoKnownReferences: 'neutral',
  Reachable: 'success',
  UnknownDueToGaps: 'neutral',
}

export function useRepositoryFileReachability({
  enabled,
  params,
  path,
  repo,
  viewerId,
}: {
  enabled: boolean
  params: RepoParams
  path: string | null
  repo: ReadableRepoSummary
  viewerId: string | null
}): RepositoryFileReachability {
  const [profile, setProfile] = useState<RepositoryReachabilityProfile>('All')
  const identity = enabled && path ? dependencyResourceKey(repo, viewerId, 'reachability', profile, path) : null
  const { owner, repo: repoName } = params
  const load = useCallback((signal: AbortSignal) => {
    if (!path) throw new Error('No file selected.')
    return loadRepositoryDependencyReachability({ data: { owner, path, profile, repo: repoName }, signal })
  }, [owner, path, profile, repoName])
  const resource = useCachedResource({
    fallbackError: 'Reachability unavailable.',
    identity,
    load,
    resource: repositoryDependencyReachabilityResource,
    version: String(repo.content_version),
  })
  return {
    presentation: identity && path
      ? fileReachabilityPresentation({
        path,
        refreshError: resource.error,
        refreshing: resource.refreshing,
        response: resource.value,
      })
      : null,
    profile,
    retry: resource.retry,
    selectProfile: setProfile,
  }
}

export function FileReachabilityHeader({ reachability }: { reachability: RepositoryFileReachability }) {
  const { presentation } = reachability
  if (presentation === null) return null
  return (
    <>
      {presentation.kind === 'entry' ? (
        <Badge variant={statusVariants[presentation.status]}>{presentation.label}</Badge>
      ) : (
        <span className={presentation.kind === 'status' && presentation.tone === 'error' ? 'text-danger-strong' : 'text-muted-foreground'}>
          {presentation.kind === 'status' ? presentation.label : 'Checking reachability…'}
        </span>
      )}
      {presentation.kind === 'status' && presentation.tone === 'error' && (
        <Button className="h-6 px-1.5 text-xs" onClick={reachability.retry} size="sm" type="button" variant="ghost">Retry</Button>
      )}
      {presentation.kind !== 'loading' && (
        <ToggleGroup
          aria-label="Reachability roots"
          className="max-w-full flex-wrap rounded-md sm:ml-auto"
          onValueChange={(value) => {
            const selected = reachabilityProfiles.find((profile) => profile.value === value)
            if (selected) reachability.selectProfile(selected.value)
          }}
          type="single"
          value={reachability.profile}
        >
          {reachabilityProfiles.map((profile) => (
            <ToggleGroupItem className="h-6 rounded-sm px-2 text-xs" key={profile.value} value={profile.value}>
              {profile.label}
            </ToggleGroupItem>
          ))}
        </ToggleGroup>
      )}
    </>
  )
}

export function FileReachabilityDetail({
  onSelectFilePath,
  reachability,
}: {
  onSelectFilePath: (path: string) => void
  reachability: RepositoryFileReachability
}) {
  const { presentation } = reachability
  if (presentation?.kind !== 'entry') return null
  return (
    <div className="mt-2 text-muted-foreground">
      {presentation.root && (
        <p className="flex min-w-0 flex-wrap items-baseline gap-x-2">
          <span>Root</span>
          <FileLink onSelectFilePath={onSelectFilePath} path={presentation.root.path} />
          <span>{presentation.root.label}</span>
        </p>
      )}
      {presentation.witness.length > 0 && (
        <ol aria-label="Path from root" className="mt-1 flex min-w-0 flex-wrap items-baseline gap-x-1.5">
          {presentation.witness.map((step, index) => (
            <Fragment key={step.kind === 'file' ? `${index}\0${step.path}` : `elided-${index}`}>
              {index > 0 && <li aria-hidden="true">→</li>}
              <li className="min-w-0">
                {step.kind === 'file'
                  ? <FileLink onSelectFilePath={onSelectFilePath} path={step.path} />
                  : <span>{step.count} more</span>}
              </li>
            </Fragment>
          ))}
        </ol>
      )}
      {presentation.reasons.length > 0 && (
        <ul aria-label="Why reachability is unknown" className="mt-1">
          {presentation.reasons.map((reason) => <li className="py-0.5" key={reason}>{reason}</li>)}
        </ul>
      )}
      {presentation.meta && <p className="mt-1">{presentation.meta}</p>}
    </div>
  )
}

export function DependencyFilePathButton({
  className,
  onSelectFilePath,
  path,
}: {
  className?: string
  onSelectFilePath: (path: string) => void
  path: string
}) {
  return (
    <button
      className={cn('rounded text-left font-mono [overflow-wrap:anywhere] hover:underline focus-visible:outline-2 focus-visible:outline-ring', className)}
      onClick={() => onSelectFilePath(path)}
      type="button"
    >
      {path}
    </button>
  )
}

export function FileLink({ onSelectFilePath, path }: { onSelectFilePath: (path: string) => void; path: string }) {
  return (
    <DependencyFilePathButton
      className="min-w-0 cursor-pointer break-all text-foreground"
      onSelectFilePath={onSelectFilePath}
      path={path}
    />
  )
}

export function DependencyImportEdge({
  children,
  className,
  onSelectFilePath,
  sourcePath,
  targetPath,
  targetTone,
}: {
  children: ReactNode
  className?: string
  onSelectFilePath: (path: string) => void
  sourcePath: string
  targetPath: string
  targetTone: string
}) {
  return (
    <div className={className}>
      <DependencyFilePathButton className="block max-w-full text-foreground" onSelectFilePath={onSelectFilePath} path={sourcePath} />
      <div className="mt-0.5 flex flex-wrap items-baseline gap-x-1.5 text-muted-foreground">
        <span>↳ imports</span>
        <DependencyFilePathButton className={targetTone} onSelectFilePath={onSelectFilePath} path={targetPath} />
        {children}
      </div>
    </div>
  )
}
