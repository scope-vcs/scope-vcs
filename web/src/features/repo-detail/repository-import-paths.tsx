import { Button } from '@/components/ui/button'
import { displayRouteFilePath } from '@/lib/route-file'
import { cn } from '@/lib/utils'
import { FileCode2, LockKeyhole, TriangleAlert } from 'lucide-react'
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

  return (
    <section className="mt-7 mb-12 scroll-mt-20 text-sm sm:mt-10" id="dependency-check">
      <div className="mb-4 flex flex-wrap items-center justify-between gap-x-3 gap-y-1 sm:mb-6">
        <h2 className="text-xl font-semibold tracking-tight sm:text-[26px] sm:leading-8">{title}</h2>
        <span aria-live="polite" className={cn('flex items-center gap-2 font-medium', count ? 'text-danger-strong' : 'text-success-strong')}>
          {count ? (
            <><TriangleAlert className="size-4" />{count.toLocaleString()} broken {count === 1 ? 'import' : 'imports'}</>
          ) : summary.edgeCount > 0 ? `${summary.edgeCount.toLocaleString()} ${summary.edgeCount === 1 ? 'import' : 'imports'} checked` : null}
        </span>
      </div>
      {atLimit && <p className="mb-3 text-muted-foreground">You can preview up to 32 moves at a time.</p>}
      {sources.length > 0 && (
        <>
          <div className="mb-1 hidden grid-cols-[34%_1fr] gap-1.5 text-[13px] text-muted-foreground min-[901px]:grid">
            <span>{standard ? 'Public source' : 'Source'}</span>
            <span className="pl-[50px]">{standard ? 'Private dependency' : 'Hidden dependency'}</span>
          </div>
          <ul className="grid gap-2">
            {sources.map(([source, edges]) => {
              const moved = selected?.has(source) ?? false
              const missing = moved && simulation !== null && simulation.afterCrossings !== null && !summary.importsBySource.has(source)
              const resolved = missing && sampleCount === count
              const uncertain = missing && !resolved
              return (
                <li
                  className="grid min-h-16 grid-cols-[minmax(0,1fr)_auto] items-center gap-1.5 py-2.5 text-xs sm:text-sm min-[901px]:grid-cols-[34%_minmax(0,1fr)_auto]"
                  key={source}
                >
                  <div className="flex min-w-0 items-center gap-1 sm:gap-2">
                    <FileCode2 className="hidden size-4 shrink-0 text-muted-foreground sm:block" />
                    <button className="min-w-0 text-left underline-offset-4 hover:underline" onClick={() => onSelectFilePath(source)} type="button">
                      <code>{displayRouteFilePath(source)}</code>
                      {!standard && edges[0] && <span className="ml-2 text-xs text-muted-foreground">{views.zoneName(edges[0].source_label)}</span>}
                    </button>
                    {resolved && <LockKeyhole className="size-3.5 shrink-0 text-success-strong" />}
                  </div>
                  <ul className="col-span-full row-start-2 pl-2 min-[901px]:col-span-1 min-[901px]:col-start-2 min-[901px]:row-start-1 min-[901px]:pl-0">
                    {edges.map(({ target_path, target_label }) => (
                      <li
                        className={cn('relative flex min-h-8 items-center gap-2.5 before:absolute before:inset-y-0 before:left-0 before:border-l before:opacity-60 first:before:top-1/2 last:before:bottom-1/2', resolved ? 'text-success-strong' : uncertain ? 'text-muted-foreground' : 'text-danger-strong')}
                        key={target_path}
                      >
                        <span aria-hidden="true" className="relative h-px w-10 shrink-0 bg-current opacity-60 after:absolute after:right-0 after:-top-[3px] after:size-[7px] after:rotate-45 after:border-t after:border-r" />
                        <button className="min-w-0 py-1 text-left underline-offset-4 hover:underline" onClick={() => onSelectFilePath(target_path)} type="button">
                          <code>{displayRouteFilePath(target_path)}</code>
                          {!standard && <span className="ml-2 text-xs text-muted-foreground">{views.zoneName(target_label)}</span>}
                        </button>
                      </li>
                    ))}
                    {uncertain && <li className="pl-12 text-xs text-muted-foreground">Not in the sample. This file may still have broken imports.</li>}
                  </ul>
                  {canMove && (
                    <Button
                      aria-label={moved ? `Undo move of ${source}` : `Preview moving ${source} to ${views.zoneName(target)}`}
                      className="h-auto min-h-9 max-w-28 justify-self-end px-2 py-1.5 text-xs whitespace-normal wrap-anywhere sm:max-w-48 sm:px-3 sm:text-[13px]"
                      disabled={!moved && atLimit}
                      onClick={() => toggle(source)}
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
        </>
      )}
      {sampleCount < count && (
        <p className="mt-2 text-[13px] text-muted-foreground">Showing {sampleCount} of {count} broken imports.</p>
      )}
      {simulation ? (
        <div className="mt-3 flex items-center justify-between gap-3 rounded-md bg-muted/60 px-3 py-2 text-[13px]" role="status">
          <div className="min-w-0">
            <strong className="mr-2 text-success-strong">Preview only</strong>
            {simulation.error ?? (simulation.pending ? 'Checking imports…' : simulation.stale ? 'Out of date. Showing current imports.'
              : <><code>{simulation.label}</code> → {views.zoneName(simulation.targetZone)}. Nothing has been saved.</>)}
          </div>
          <Button onClick={() => onChange(null)} size="sm" type="button" variant="secondary">Undo</Button>
        </div>
      ) : sources.length > 0 && (
        <p className="mt-4 text-[13px] leading-5 text-muted-foreground">
          {target ? `Preview moving source files to ${views.zoneName(target)}. The dependencies stay hidden.`
            : 'Choose a destination zone in the rule simulator to preview a move.'}
        </p>
      )}
    </section>
  )
}
