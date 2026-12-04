import type { RepoViews } from '@/api/repo-views'
import type { RepositoryDependencyFindingResponse, ZoneId } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Select } from '@/components/ui/select'
import { cn } from '@/lib/utils'
import { type SubmitEvent, useId, useState } from 'react'
import type { DependencyClosureSummary } from './repository-dependency-closure-model'
import {
  whatIfCandidatePaths,
  whatIfDraftMove,
  whatIfTargetZones,
  type WhatIfCount,
  type WhatIfDraft,
  type WhatIfPresentation,
} from './repository-dependency-what-if-model'

const countTones: Record<WhatIfCount['tone'], string> = {
  better: 'text-success-strong',
  same: 'text-muted-foreground',
  worse: 'text-danger-strong',
}

export function RuleSimulatorDialogBody({
  error,
  initialMove,
  onReset,
  onSelectFilePath,
  onSimulate,
  pending,
  result,
  summary,
  views,
}: {
  error: string | null
  initialMove: { path: string; targetZone: ZoneId } | null
  onReset: () => void
  onSelectFilePath: (path: string) => void
  onSimulate: (path: string, targetZone: ZoneId) => void
  pending: boolean
  result: WhatIfPresentation | null
  summary: DependencyClosureSummary
  views: Pick<RepoViews, 'zoneName' | 'zones'>
}) {
  const candidates = whatIfCandidatePaths(summary)
  const targetOptions = whatIfTargetZones(views)
  const [draft, setDraft] = useState<WhatIfDraft>(() => ({
    path: initialMove?.path ?? candidates[0] ?? '',
    targetZone: initialMove?.targetZone ?? targetOptions[0]?.id ?? null,
  }))
  const pathsId = useId()
  const move = whatIfDraftMove(draft)
  const quickPicks = summary.brokenTargetPaths.slice(0, 6)

  function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault()
    if (!move) return
    onSimulate(move.path, move.target_zone)
  }

  function clear() {
    setDraft({ path: '', targetZone: targetOptions[0]?.id ?? null })
    onReset()
  }

  return (
    <>
      <DialogHeader>
        <DialogTitle>Rule simulator</DialogTitle>
        <DialogDescription>
          Preview how moving a file to another zone affects broken imports across all {summary.views.length} views. Nothing is saved.
        </DialogDescription>
      </DialogHeader>
      {quickPicks.length > 0 && (
        <div className="space-y-1.5">
          <p className="text-xs text-muted-foreground">Broken target files</p>
          <div className="flex flex-wrap gap-1.5">
            {quickPicks.map((path) => (
              <Button
                className="h-6 px-2 font-mono text-xs"
                key={path}
                onClick={() => setDraft({ ...draft, path })}
                size="sm"
                type="button"
                variant="secondary"
              >
                {path}
              </Button>
            ))}
          </div>
        </div>
      )}
      <form className="grid gap-2 sm:grid-cols-[minmax(0,1fr)_auto_auto]" onSubmit={submit}>
        <Input
          aria-label="File path"
          className="h-8 min-w-0 font-mono text-xs md:text-xs"
          list={pathsId}
          onChange={(event) => setDraft({ ...draft, path: event.target.value })}
          placeholder="src/path/to/file.ts"
          value={draft.path}
        />
        <datalist id={pathsId}>
          {candidates.map((path) => <option key={path} value={path} />)}
        </datalist>
        <Select
          aria-label="Move to zone"
          className="min-w-36"
          onChange={(event) => setDraft({ ...draft, targetZone: event.target.value === '' ? null : event.target.value })}
          value={draft.targetZone ?? ''}
        >
          <option value="">Choose a zone</option>
          {targetOptions.map((zone) => (
            <option key={zone.id} value={zone.id}>Move to {zone.name}</option>
          ))}
        </Select>
        <Button disabled={!move || pending} size="sm" type="submit">
          {pending ? 'Simulating…' : 'Simulate'}
        </Button>
      </form>
      {initialMove !== null && (
        <div>
          <Button className="h-7 px-2" onClick={clear} size="sm" type="button" variant="ghost">
            Reset preview
          </Button>
        </div>
      )}
      {error && <p className="text-xs text-danger-strong" role="alert">{error}</p>}
      {result && !pending && (
        <WhatIfResult onSelectFilePath={onSelectFilePath} result={result} views={views} />
      )}
    </>
  )
}

function WhatIfResult({
  onSelectFilePath,
  result,
  views,
}: {
  onSelectFilePath: (path: string) => void
  result: WhatIfPresentation
  views: Pick<RepoViews, 'zoneName'>
}) {
  if (result.kind === 'status') {
    return (
      <p
        className={cn('border-t border-border pt-3 text-xs', result.tone === 'error' ? 'text-danger-strong' : 'text-muted-foreground')}
        role="status"
      >
        {result.label}
      </p>
    )
  }
  return (
    <div className="space-y-4 border-t border-border pt-3 text-xs" role="status">
      <p className="text-sm text-foreground">{result.summary}.</p>
      <dl className="grid w-fit grid-cols-[auto_auto] gap-x-4 gap-y-1 tabular-nums">
        <CountRow count={result.crossings} label="Broken imports" />
        <CountRow count={result.anyone} label="Hidden from an open view" />
      </dl>
      {result.introduced.length > 0 && (
        <div className="space-y-1">
          <p className="font-medium text-danger-strong">Introduced ({result.introducedCount})</p>
          <SimulatorFindingList
            findings={result.introduced}
            label="Imports this move would hide from some readers"
            onSelectFilePath={onSelectFilePath}
            views={views}
          />
        </div>
      )}
      {result.resolved.length > 0 && (
        <div className="space-y-1">
          <p className="font-medium text-success-strong">Resolved ({result.resolvedCount})</p>
          <SimulatorFindingList
            findings={result.resolved}
            label="Imports this move would make visible"
            onSelectFilePath={onSelectFilePath}
            views={views}
          />
        </div>
      )}
    </div>
  )
}

function SimulatorFindingList({
  findings,
  label,
  onSelectFilePath,
  views,
}: {
  findings: readonly RepositoryDependencyFindingResponse[]
  label: string
  onSelectFilePath: (path: string) => void
  views: Pick<RepoViews, 'zoneName'>
}) {
  return (
    <ul aria-label={label} className="divide-y divide-border border-t border-border">
      {findings.map((finding) => {
        const targetTone = finding.severity === 'Anyone' ? 'text-danger-strong' : 'text-warning-strong'
        return (
          <li className="py-2" key={`${finding.source_path}\0${finding.target_path}`}>
            <button
              className="block rounded text-left font-mono text-foreground [overflow-wrap:anywhere] hover:underline focus-visible:outline-2 focus-visible:outline-ring"
              onClick={() => onSelectFilePath(finding.source_path)}
              type="button"
            >
              {finding.source_path}
            </button>
            <div className="mt-0.5 flex flex-wrap items-baseline gap-x-1.5 text-muted-foreground">
              <span>↳ imports</span>
              <button
                className={cn('rounded text-left font-mono [overflow-wrap:anywhere] hover:underline focus-visible:outline-2 focus-visible:outline-ring', targetTone)}
                onClick={() => onSelectFilePath(finding.target_path)}
                type="button"
              >
                {finding.target_path}
              </button>
              <span>({views.zoneName(finding.source_label)} → {views.zoneName(finding.target_label)})</span>
            </div>
          </li>
        )
      })}
    </ul>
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
