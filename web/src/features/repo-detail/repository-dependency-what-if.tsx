import type { RepoViews } from '@/api/repo-views'
import type { ReadableRepoSummary, RepoParams } from '@/api/types'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Select } from '@/components/ui/select'
import { useCachedResource } from '@/lib/use-cached-resource'
import { cn } from '@/lib/utils'
import { loadRepositoryDependencyWhatIf } from '@/routes/-repo-dependency-actions'
import { type SubmitEvent, useCallback, useId, useState } from 'react'
import { DependencyFindingList } from './repository-dependency-check-view'
import { ClosureMatrixTable } from './repository-dependency-closure-matrix'
import type { ClosureMatrix } from './repository-dependency-closure-model'
import {
  repositoryDependencyWhatIfIdentity,
  repositoryDependencyWhatIfResource,
} from './repository-dependency-map-resources'
import {
  whatIfCandidatePaths,
  whatIfDraftMove,
  whatIfPresentation,
  whatIfTargetViews,
  type WhatIfCount,
  type WhatIfDraft,
  type WhatIfPresentation,
} from './repository-dependency-what-if-model'

const countTones: Record<WhatIfCount['tone'], string> = {
  better: 'text-success-strong',
  same: 'text-muted-foreground',
  worse: 'text-danger-strong',
}

const EMPTY_DRAFT: WhatIfDraft = { path: '', targetView: null }

type SubmittedMove = { path: string; targetView: string }

export function RepositoryDependencyWhatIf({
  matrix,
  onSelectFilePath,
  params,
  repo,
  viewerId,
  views,
}: {
  matrix: ClosureMatrix
  onSelectFilePath: (path: string) => void
  params: RepoParams
  repo: ReadableRepoSummary
  viewerId: string | null
  views: Pick<RepoViews, 'definitions' | 'name'>
}) {
  const [draft, setDraft] = useState<WhatIfDraft>(EMPTY_DRAFT)
  const [submitted, setSubmitted] = useState<SubmittedMove | null>(null)
  const pathsId = useId()
  const candidates = whatIfCandidatePaths(matrix)
  const move = whatIfDraftMove(draft)
  const { owner, repo: repoName } = params
  const identity = submitted
    ? repositoryDependencyWhatIfIdentity(repo, viewerId, submitted.path, submitted.targetView)
    : null
  const load = useCallback((signal: AbortSignal) => {
    if (submitted === null) throw new Error('No visibility change was submitted.')
    return loadRepositoryDependencyWhatIf({
      data: {
        moves: [{ path: submitted.path, target_view: submitted.targetView }],
        owner,
        repo: repoName,
      },
      signal,
    })
  }, [owner, repoName, submitted])
  const resource = useCachedResource({
    fallbackError: 'Simulation failed.',
    identity,
    load,
    resource: repositoryDependencyWhatIfResource,
    version: String(repo.content_version),
  })
  const pending = resource.status === 'loading'
  const result: WhatIfPresentation | null = resource.value ? whatIfPresentation(resource.value) : null
  const error = resource.status === 'failed' ? resource.error : null

  function simulate(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault()
    if (!move) return
    setSubmitted({ path: move.path, targetView: move.target_view })
  }

  function reset() {
    setDraft(EMPTY_DRAFT)
    setSubmitted(null)
  }

  return (
    <section aria-label="Simulate a visibility change" className="mt-5 max-w-4xl border-t border-border pt-4 text-xs">
      <p className="text-sm font-medium text-foreground">Simulate a visibility change</p>
      <p className="mt-1 text-muted-foreground">Preview how imports between views change if a file moves to another view. Nothing is saved.</p>
      <form className="mt-3 flex flex-wrap items-end gap-2" onSubmit={simulate}>
        <label className="flex min-w-48 flex-1 flex-col gap-1">
          <span className="text-muted-foreground">File</span>
          <Input
            className="h-8 font-mono text-xs md:text-xs"
            list={pathsId}
            onChange={(event) => setDraft({ ...draft, path: event.target.value })}
            placeholder="src/path/to/file.ts"
            value={draft.path}
          />
          <datalist id={pathsId}>
            {candidates.map((path) => <option key={path} value={path} />)}
          </datalist>
        </label>
        <label className="flex flex-col gap-1">
          <span className="text-muted-foreground">Move to view</span>
          <Select
            className="min-w-36"
            onChange={(event) => setDraft({ ...draft, targetView: event.target.value === '' ? null : event.target.value })}
            value={draft.targetView ?? ''}
          >
            <option value="">Choose a view</option>
            {whatIfTargetViews(views.definitions).map((view) => (
              <option key={view.id} value={view.id}>{view.name}</option>
            ))}
          </Select>
        </label>
        <Button disabled={!move || pending} size="sm" type="submit">
          {pending ? 'Simulating…' : 'Simulate'}
        </Button>
        {submitted !== null && (
          <Button onClick={reset} size="sm" type="button" variant="ghost">Reset simulation</Button>
        )}
      </form>
      {error && <p className="mt-2 text-danger-strong" role="alert">{error}</p>}
      {result && !pending && (
        <WhatIfResult onSelectFilePath={onSelectFilePath} result={result} views={views} />
      )}
    </section>
  )
}

function WhatIfResult({
  onSelectFilePath,
  result,
  views,
}: {
  onSelectFilePath: (path: string) => void
  result: WhatIfPresentation
  views: Pick<RepoViews, 'name'>
}) {
  if (result.kind === 'status') {
    return (
      <p className={cn('mt-3', result.tone === 'error' ? 'text-danger-strong' : 'text-muted-foreground')} role="status">
        {result.label}
      </p>
    )
  }
  return (
    <div className="mt-4" role="status">
      <p className="text-foreground">{result.summary}.</p>
      <dl className="mt-2 grid w-fit grid-cols-[auto_auto] gap-x-4 gap-y-1 tabular-nums">
        <CountRow count={result.crossings} label="Imports reaching hidden files" />
        <CountRow count={result.anyone} label="Hidden from an open view" />
      </dl>
      {result.introduced.length > 0 && (
        <div className="mt-4">
          <p className="font-medium text-danger-strong">Introduced {result.introduced.length}</p>
          <DependencyFindingList
            findings={result.introduced}
            label="Imports this move would hide from some readers"
            onSelectFilePath={onSelectFilePath}
            views={views}
          />
        </div>
      )}
      {result.resolved.length > 0 && (
        <div className="mt-4">
          <p className="font-medium text-success-strong">Resolved {result.resolved.length}</p>
          <DependencyFindingList
            findings={result.resolved}
            label="Imports this move would make visible"
            onSelectFilePath={onSelectFilePath}
            views={views}
          />
        </div>
      )}
      {result.afterMatrix.kind === 'matrix' && (
        <div className="mt-4">
          <p className="font-medium text-foreground">Imports between views after the move</p>
          <ClosureMatrixTable matrix={result.afterMatrix.matrix} onSelectFilePath={onSelectFilePath} views={views} />
        </div>
      )}
    </div>
  )
}

function CountRow({ count, label }: { count: WhatIfCount; label: string }) {
  return (
    <>
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="text-foreground">
        {count.before} → {count.after} <span className={countTones[count.tone]}>({count.delta})</span>
      </dd>
    </>
  )
}
