import { Badge } from '../../components/ui/badge'
import { cn } from '../../lib/utils'
import { ChevronRight } from 'lucide-react'
import { DependencyPath } from './repository-dependency-check-view'
import type {
  ProjectionDivergence,
  ProjectionsPresentation,
  ProjectionViewRow,
} from './repository-dependency-projections-model'

export function RepositoryDependencyProjections({
  onSelectFilePath,
  presentation,
}: {
  onSelectFilePath: (path: string) => void
  presentation: ProjectionsPresentation
}) {
  if (presentation.kind === 'empty') return null
  return (
    <div className="mt-5 max-w-4xl border-t border-border pt-4 text-xs">
      <p className="text-sm font-medium text-foreground">Import resolution by view</p>
      {presentation.kind === 'views' ? (
        <>
          <p className="mt-1 text-muted-foreground">
            Each view is analyzed with only the files it contains. Imports that resolve differently are listed.
          </p>
          <ul aria-label="Import resolution by view" className="mt-2">
            {presentation.rows.map((row) => (
              <ProjectionView key={row.viewId} onSelectFilePath={onSelectFilePath} row={row} />
            ))}
          </ul>
          <p className="mt-3 text-muted-foreground">{presentation.meta}</p>
        </>
      ) : (
        <p className={cn('mt-1', presentation.kind === 'failed' ? 'text-danger-strong' : 'text-muted-foreground')}>
          {presentation.kind === 'failed' ? presentation.label : 'Analyzing each view…'}
        </p>
      )}
    </div>
  )
}

function ProjectionView({
  onSelectFilePath,
  row,
}: {
  onSelectFilePath: (path: string) => void
  row: ProjectionViewRow
}) {
  const heading = (
    <>
      <span className="font-medium text-foreground">{row.viewName}</span>
      <Badge variant={row.status.variant}>{row.status.label}</Badge>
      {row.counts && <span className="tabular-nums text-muted-foreground">{row.counts}</span>}
      {row.error && <span className="text-danger-strong">{row.error}</span>}
      {row.divergenceSummary && (
        <span className={row.divergences.length > 0 ? 'text-warning-strong' : 'text-muted-foreground'}>
          {row.divergenceSummary}
        </span>
      )}
    </>
  )
  if (row.divergences.length === 0) {
    return (
      <li className="flex flex-wrap items-center gap-x-3 gap-y-1 border-t border-border py-2.5 pl-5">{heading}</li>
    )
  }
  return (
    <li className="border-t border-border py-2.5">
      <details className="group">
        <summary className="flex w-fit cursor-pointer list-none flex-wrap items-center gap-x-3 gap-y-1 rounded focus-visible:outline-2 focus-visible:outline-ring [&::-webkit-details-marker]:hidden">
          <ChevronRight
            aria-hidden="true"
            className="-mr-1 size-3.5 text-muted-foreground transition-transform group-open:rotate-90"
          />
          {heading}
        </summary>
        <ul aria-label={`${row.viewName} imports that resolve differently`} className="mt-2 pl-5">
          {row.divergences.map((divergence) => (
            <DivergentResolution
              divergence={divergence}
              key={divergence.key}
              onSelectFilePath={onSelectFilePath}
              viewName={row.viewName}
            />
          ))}
        </ul>
      </details>
    </li>
  )
}

function DivergentResolution({
  divergence,
  onSelectFilePath,
  viewName,
}: {
  divergence: ProjectionDivergence
  onSelectFilePath: (path: string) => void
  viewName: string
}) {
  return (
    <li className="grid gap-1 border-t border-border py-2 sm:grid-cols-[minmax(0,2fr)_minmax(0,3fr)] sm:gap-x-4">
      <DependencyPath onSelectFilePath={onSelectFilePath} path={divergence.sourcePath} tone="source" viewName={viewName} />
      <p className="self-end text-muted-foreground">
        {divergence.parts.map((part) => part.kind === 'text' ? (
          <span key={part.key}>{part.text}</span>
        ) : (
          <button
            className="break-all rounded font-mono text-foreground hover:underline focus-visible:outline-2 focus-visible:outline-ring"
            key={part.key}
            onClick={() => onSelectFilePath(part.path)}
            type="button"
          >
            {part.path}
          </button>
        ))}
      </p>
    </li>
  )
}
