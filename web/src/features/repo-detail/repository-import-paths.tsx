import { Button } from '@/components/ui/button'
import { displayRouteFilePath } from '@/lib/route-file'
import { cn } from '@/lib/utils'
import { ArrowRight, Check, CornerDownRight } from 'lucide-react'
import { useRepoViews } from './repo-layout-context'
import type { ActiveDependencySimulation } from './repository-dependency-boundaries-dialog'
import type { VisibilityPreview } from './repository-dependency-what-if-model'
import type { DependencyClosureSummary } from './repository-dependency-closure-model'

export function ImportPaths({
  onChange,
  onSelectFilePath,
  simulation,
  summary,
}: {
  onChange: (move: VisibilityPreview | null) => void
  onSelectFilePath: (path: string) => void
  simulation: ActiveDependencySimulation | null
  summary: DependencyClosureSummary
}) {
  const views = useRepoViews()
  const privateZones = views.zones.filter((zone) => views.zoneKind(zone) === 'full')
  const target = privateZones.length === 1 ? privateZones[0] : undefined
  const selected = simulation?.sources
  const atLimit = (selected?.size ?? 0) >= 32
  const count = summary.crossingCount
  const imports = new Map(summary.importsBySource)
  for (const [path, edges] of selected ?? []) {
    if (edges.length && !imports.has(path)) imports.set(path, edges)
  }
  const sources = [...imports].sort(([a], [b]) => a.localeCompare(b))
  const sampleCount = [...summary.importsBySource.values()].reduce((sum, edges) => sum + edges.length, 0)
  const standard = views.anyone !== null && views.name(views.anyone) === 'Public'
    && views.zones.length === 2 && target !== undefined && views.zoneName(target) === 'Private'
    && views.zones.some((zone) => views.zoneKind(zone) === 'anyone')
  const canMove = target !== undefined && (!simulation || simulation.targetZone === target)
  const title = summary.edgeCount === 0 ? 'No confirmed imports' : count === 0 ? 'No broken imports found'
    : standard ? 'Public code imports private files' : 'Imports reach hidden files'

  function toggle(source: string) {
    if (!target) return
    const next = new Map(selected)
    if (!next.delete(source)) next.set(source, imports.get(source) ?? [])
    onChange(next.size ? { sources: next, targetZone: target } : null)
  }

  const before = simulation?.beforeCrossings ?? null
  const showReset = simulation && (!canMove || selected?.size !== 1 || !imports.has(simulation.label))
  return (
    <section className="scroll-mt-(--app-topbar) text-sm" id="dependency-check">
      <div className="flex min-h-9 flex-wrap items-center gap-x-4 gap-y-1">
        <h2 className="text-lg font-semibold tracking-tight sm:text-xl">{title}</h2>
        <span aria-live="polite" className={cn('text-[13px] font-medium tabular-nums', count ? 'text-danger-strong' : 'text-success-strong')}>
          {count || before !== null ? (
            <>{before !== null && `${before.toLocaleString()} → `}{count.toLocaleString()} broken {count === 1 ? 'import' : 'imports'}</>
          ) : summary.edgeCount > 0 ? `${summary.edgeCount.toLocaleString()} ${summary.edgeCount === 1 ? 'import' : 'imports'} checked` : null}
        </span>
      </div>
      {simulation ? (
        <div className="mt-1 flex items-center justify-between gap-3 text-[13px] leading-5" role="status">
          <div className="min-w-0">
            <strong className="mr-2 font-medium">Preview only</strong>
            {simulation.error ? <span className="text-danger-strong">{simulation.error}</span>
              : simulation.pending ? 'Checking imports…' : simulation.stale ? 'Out of date. Showing current imports.'
              : <><code>{simulation.label}</code> → {views.zoneName(simulation.targetZone)}. Nothing has been saved.</>}
          </div>
          {showReset && (
            <Button onClick={() => onChange(null)} size="sm" type="button" variant="secondary">Reset preview</Button>
          )}
        </div>
      ) : sources.length > 0 && (
        <p className="mt-1 text-[13px] leading-5 text-muted-foreground">
          {target ? `Preview moving source files to ${views.zoneName(target)}. Dependencies stay hidden.`
            : 'Choose a destination zone in the rule simulator to preview a move.'}
        </p>
      )}
      {atLimit && <p className="mt-2 text-muted-foreground">You can preview up to 32 moves at a time.</p>}
      {sources.length > 0 && (
        <div className="mt-4 grid grid-cols-1 md:grid-cols-[minmax(0,1fr)_minmax(0,1.15fr)_auto] md:gap-x-4">
          <div className="col-span-full hidden grid-cols-subgrid border-b border-border pb-2 text-xs text-muted-foreground md:grid">
            <span>{standard ? 'Public source' : 'Source'}</span>
            <span className="pl-7">{standard ? 'Private dependency' : 'Hidden dependency'}</span>
          </div>
          <ul className="col-span-full grid grid-cols-subgrid">
            {sources.map(([source, edges]) => {
              const moved = selected?.has(source) ?? false
              const missing = moved && simulation !== null && simulation.afterCrossings !== null && !summary.importsBySource.has(source)
              const resolved = missing && sampleCount === count
              const uncertain = missing && !resolved
              return (
                <li
                  className="col-span-full grid min-w-0 grid-cols-subgrid items-start gap-y-0.5 py-3 font-mono text-xs leading-5 sm:text-[13px] md:py-2"
                  key={source}
                >
                  <button
                    className="min-w-0 justify-self-start py-1 md:py-1.5 text-left text-balance underline-offset-4 hover:underline"
                    onClick={() => onSelectFilePath(source)}
                    type="button"
                  >
                    {displayRouteFilePath(source)}
                    {!standard && edges[0] && <span className="ml-2 font-sans text-xs text-muted-foreground">{views.zoneName(edges[0].source_label)}</span>}
                  </button>
                  <ul className="min-w-0 md:pt-0.5">
                    {edges.map(({ target_path, target_label }) => (
                      <li
                        className={cn('flex items-start gap-3', resolved ? 'text-success-strong' : uncertain ? 'text-muted-foreground' : 'text-danger-strong')}
                        key={target_path}
                      >
                        {resolved ? <Check aria-label="Resolved" className="mt-1.5 size-4 shrink-0" /> : (
                          <>
                            <ArrowRight aria-hidden="true" className="mt-1.5 hidden size-4 shrink-0 md:block" />
                            <CornerDownRight aria-hidden="true" className="mt-1.5 size-4 shrink-0 md:hidden" />
                          </>
                        )}
                        <button className="min-w-0 py-1 text-left text-balance underline-offset-4 hover:underline" onClick={() => onSelectFilePath(target_path)} type="button">
                          {displayRouteFilePath(target_path)}
                          {!standard && <span className="ml-2 font-sans text-xs text-muted-foreground">{views.zoneName(target_label)}</span>}
                        </button>
                      </li>
                    ))}
                    {uncertain && <li className="pl-7 font-sans text-xs text-muted-foreground">Not in the sample. This file may still have broken imports.</li>}
                  </ul>
                  {canMove && (
                    <Button
                      aria-label={moved ? `Undo move of ${source}` : `Preview moving ${source} to ${views.zoneName(target)}`}
                      className="h-auto min-h-8 max-w-full justify-self-start px-2 py-1.5 font-sans text-[13px] whitespace-normal wrap-anywhere md:max-w-48 md:justify-self-end"
                      disabled={!moved && atLimit}
                      onClick={() => toggle(source)}
                      size="sm"
                      type="button"
                      variant="secondary"
                    >
                      {moved ? 'Undo' : `Preview move to ${views.zoneName(target)}`}
                    </Button>
                  )}
                </li>
              )
            })}
          </ul>
        </div>
      )}
      {sampleCount < count && (
        <p className="mt-2 text-[13px] text-muted-foreground">Showing {sampleCount} of {count} broken imports.</p>
      )}
    </section>
  )
}
