import type { RepoViews } from '../../api/repo-views'
import { cn } from '../../lib/utils'
import { useState } from 'react'
import { DependencyPath } from './repository-dependency-check-view'
import {
  isCrossing,
  selectedClosureCell,
  type ClosureCell,
  type ClosureCellTone,
  type ClosureMatrix,
  type ClosurePresentation,
} from './repository-dependency-closure-model'

const cellTones: Record<ClosureCellTone, string> = {
  anyone: 'border-danger-border bg-danger-soft text-danger-strong',
  assigned: 'border-warning-border bg-warning-soft text-warning-strong',
  empty: 'border-transparent text-muted-foreground',
  safe: 'border-transparent text-foreground',
}

export function RepositoryDependencyClosureMatrix({
  onSelectFilePath,
  presentation,
  views,
}: {
  onSelectFilePath: (path: string) => void
  presentation: ClosurePresentation
  views: Pick<RepoViews, 'name'>
}) {
  if (presentation.kind === 'empty' || presentation.kind === 'unsupported') return null
  return (
    <div className="mt-5 max-w-4xl border-t border-border pt-4 text-xs">
      <p className="text-sm font-medium text-foreground">Imports between views</p>
      {presentation.kind === 'matrix' ? (
        <ClosureMatrixTable matrix={presentation.matrix} onSelectFilePath={onSelectFilePath} views={views} />
      ) : (
        <p className={cn('mt-1', presentation.kind === 'failed' ? 'text-danger-strong' : 'text-muted-foreground')}>
          {presentation.kind === 'failed' ? presentation.label : 'Mapping imports between views…'}
        </p>
      )}
    </div>
  )
}

export function ClosureMatrixTable({
  matrix,
  onSelectFilePath,
  views,
}: {
  matrix: ClosureMatrix
  onSelectFilePath: (path: string) => void
  views: Pick<RepoViews, 'name'>
}) {
  const [selectedKey, setSelectedKey] = useState<string | null>(null)
  const selected = selectedClosureCell(matrix, selectedKey)
  const columnName = (id: string) => matrix.columns.find((column) => column.id === id)?.name ?? views.name(id)

  return (
    <>
      <p className="mt-1 text-muted-foreground">{matrix.summary}. Rows import from columns.</p>
      <div className="mt-3 overflow-x-auto">
        <table className="border-separate border-spacing-1 text-left tabular-nums">
          <caption className="sr-only">{matrix.summary}</caption>
          <thead>
            <tr>
              <th className="px-2 pb-1 font-normal text-muted-foreground" scope="col">
                <span className="sr-only">Files in</span>
              </th>
              {matrix.columns.map((column) => (
                <th className="min-w-16 px-2 pb-1 text-center font-medium text-foreground" key={column.id} scope="col">
                  <span className="sr-only">Imports from </span>{column.name}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {matrix.rows.map((row) => (
              <tr key={row.view.id}>
                <th className="whitespace-nowrap pr-3 font-medium text-foreground" scope="row">
                  <span className="sr-only">Files in </span>{row.view.name}
                </th>
                {row.cells.map((cell) => (
                  <td className="p-0" key={cell.key}>
                    <MatrixCell
                      cell={cell}
                      description={cellDescription(cell, columnName)}
                      onToggle={() => setSelectedKey(selectedKey === cell.key ? null : cell.key)}
                      selected={selected?.key === cell.key}
                    />
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <MatrixLegend />
      {selected && (
        <CrossingSamples
          cell={selected}
          columnName={columnName}
          onSelectFilePath={onSelectFilePath}
          views={views}
        />
      )}
      <p className="mt-3 text-muted-foreground">{matrix.meta}</p>
    </>
  )
}

function MatrixCell({
  cell,
  description,
  onToggle,
  selected,
}: {
  cell: ClosureCell
  description: string
  onToggle: () => void
  selected: boolean
}) {
  const className = cn(
    'flex h-8 w-full min-w-16 items-center justify-center rounded-md border px-2 font-mono',
    cellTones[cell.tone],
  )
  if (!isCrossing(cell)) {
    return (
      <span className={className}>
        {cell.tone === 'empty' ? <><span aria-hidden="true">—</span><span className="sr-only">None</span></> : cell.text}
      </span>
    )
  }
  return (
    <button
      aria-expanded={selected}
      aria-label={description}
      className={cn(
        className,
        'cursor-pointer font-semibold hover:border-border-strong focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring',
        selected && 'outline-2 outline-offset-1 outline-ring',
      )}
      onClick={onToggle}
      type="button"
    >
      {cell.text}
    </button>
  )
}

function MatrixLegend() {
  return (
    <ul aria-label="Matrix legend" className="mt-2 flex flex-wrap gap-x-4 gap-y-1 text-muted-foreground">
      <li className="flex items-center gap-1.5">
        <span aria-hidden="true" className={cn('size-2.5 rounded-sm border', cellTones.anyone)} />
        Hidden from an open view
      </li>
      <li className="flex items-center gap-1.5">
        <span aria-hidden="true" className={cn('size-2.5 rounded-sm border', cellTones.assigned)} />
        Hidden from assigned readers
      </li>
      <li>Select a highlighted cell to see its imports.</li>
    </ul>
  )
}

function CrossingSamples({
  cell,
  columnName,
  onSelectFilePath,
  views,
}: {
  cell: ClosureCell
  columnName: (id: string) => string
  onSelectFilePath: (path: string) => void
  views: Pick<RepoViews, 'name'>
}) {
  return (
    <section aria-label={`${columnName(cell.source)} files importing ${columnName(cell.target)} files`} className="mt-4">
      <p className="font-medium text-foreground">
        {columnName(cell.source)} files importing {columnName(cell.target)} files
      </p>
      <p className="mt-0.5 text-muted-foreground">
        Hidden from {cell.exposedViews.map((view) => views.name(view)).join(', ')}
      </p>
      <ul className="mt-2">
        {cell.samples.map((edge) => (
          <li
            className="grid grid-cols-[minmax(0,1fr)_1rem_minmax(0,1fr)] items-center gap-x-2 border-t border-border py-2.5 sm:gap-x-4"
            key={`${edge.source_path}\0${edge.target_path}`}
          >
            <DependencyPath
              onSelectFilePath={onSelectFilePath}
              path={edge.source_path}
              tone="source"
              viewName={views.name(edge.source_label)}
            />
            <span aria-label="imports" className="text-center text-muted-foreground">→</span>
            <DependencyPath
              onSelectFilePath={onSelectFilePath}
              path={edge.target_path}
              tone={edge.severity === 'Anyone' ? 'anyone' : 'assigned'}
              viewName={views.name(edge.target_label)}
            />
          </li>
        ))}
      </ul>
      {cell.hiddenSampleCount > 0 && (
        <p className="border-t border-border pt-2 text-muted-foreground">
          {cell.hiddenSampleCount} more {cell.hiddenSampleCount === 1 ? 'import' : 'imports'} not shown
        </p>
      )}
    </section>
  )
}

function cellDescription(cell: ClosureCell, columnName: (id: string) => string) {
  const imports = `${cell.edgeCount} ${cell.edgeCount === 1 ? 'import' : 'imports'} from ${columnName(cell.source)} files into ${columnName(cell.target)} files`
  return `${imports}, hidden from ${cell.exposedViews.map(columnName).join(', ')}`
}
