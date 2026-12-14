import { NavigationSearch } from '@/components/navigation-search'
import { Button } from '@/components/ui/button'
import { BlockSkeleton, TextSkeleton } from '@/components/ui/skeleton'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { VisibilityBadge } from '@/components/visibility-badge'
import { cn } from '@/lib/utils'
import { ChevronRight, ChevronsDownUp, ChevronsUpDown } from 'lucide-react'
import type { ViewId } from '@/api/types.generated'
import { VisibilityTransitions } from './changed-path-context'
import type { ReactNode } from 'react'
import {
  canOpenChangedPath,
  groupChangedPaths,
  visibilitySummary,
  type ChangedPath,
  type ChangedPathFilter,
} from './changed-paths-model'

const FILTER_LABELS: Record<ChangedPathFilter, string> = {
  all: 'All',
  visibility: 'Visibility',
  Added: 'Added',
  Modified: 'Modified',
  Renamed: 'Renamed',
  Deleted: 'Deleted',
}

const KIND_CLASS = {
  Added: 'text-success-strong',
  Modified: 'text-warning-strong',
  Renamed: 'text-info-strong',
  Deleted: 'text-danger-strong',
} as const

const LIST_CLASS = 'lg:max-h-[min(70vh,720px)] lg:overflow-y-auto'
const TOOLBAR_CLASS = 'flex flex-wrap items-center justify-between gap-x-2 gap-y-2 border-b border-border py-2 sm:gap-x-4 sm:py-3'
const TOOLBAR_HEADING = <h2 className="sr-only">Changes</h2>

export function ChangedPathsToolbar({
  allOpen,
  counts,
  filter,
  onFilterChange,
  onOpenNavigation,
  onQueryChange,
  onToggleAll,
  query,
  visibility,
}: {
  allOpen: boolean | null
  counts: { filter: ChangedPathFilter; count: number }[]
  filter: ChangedPathFilter
  onFilterChange: (filter: ChangedPathFilter) => void
  onOpenNavigation: () => void
  onQueryChange: (query: string) => void
  onToggleAll: () => void
  query: string
  visibility: ReturnType<typeof visibilitySummary>
}) {
  return (
    <div className={TOOLBAR_CLASS}>
      {TOOLBAR_HEADING}
      <select
        aria-label="Show changes"
        className="h-11 max-w-full rounded-md border border-input bg-background px-2 text-base sm:hidden"
        onChange={(event) => onFilterChange(event.target.value as ChangedPathFilter)}
        value={filter}
      >
        {counts.map(({ filter, count }) => (
          <option key={filter} value={filter}>{FILTER_LABELS[filter]} ({count})</option>
        ))}
      </select>
      <ToggleGroup
        aria-label="Show changes"
        className="max-w-full flex-wrap gap-1 rounded-none border-0 bg-transparent p-0 max-sm:hidden"
        onValueChange={(value) => value && onFilterChange(value as ChangedPathFilter)}
        type="single"
        value={filter}
      >
        {counts.map(({ filter, count }) => (
          <ToggleGroupItem className="gap-1.5 rounded px-2 text-xs data-[state=on]:bg-muted data-[state=on]:shadow-none" key={filter} value={filter}>
            {filter === 'visibility' && visibility && <VisibilityBadge compact visibility={visibility.label} />}
            {FILTER_LABELS[filter]}
            <span className="tabular-nums text-muted-foreground">{count}</span>
          </ToggleGroupItem>
        ))}
      </ToggleGroup>
      <div className="flex min-w-0 flex-1 items-center gap-2 max-[26rem]:basis-full sm:max-w-sm sm:basis-72">
        <NavigationSearch
          clearLabel="Clear path filter"
          label="Filter changed paths"
          onChange={onQueryChange}
          onOpen={onOpenNavigation}
          placeholder="Filter paths…"
          value={query}
        />
        {allOpen !== null && !query.trim() && (
          <Button
            className="px-2 text-xs"
            onClick={onToggleAll}
            size="sm"
            title={allOpen ? 'Collapse all' : 'Expand all'}
            type="button"
            variant="ghost"
          >
            <span className="sm:hidden">{allOpen ? <ChevronsDownUp /> : <ChevronsUpDown />}</span>
            <span className="max-sm:sr-only">{allOpen ? 'Collapse all' : 'Expand all'}</span>
          </Button>
        )}
      </div>
    </div>
  )
}

export function ChangedPathsList({
  countVisibility,
  onSelect,
  onToggleGroup,
  openGroups,
  paths,
  query,
  selectedPath,
  single,
  view,
}: {
  countVisibility: boolean
  onSelect: (path: ChangedPath) => void
  onToggleGroup: (group: string) => void
  openGroups: ReadonlySet<string>
  paths: ChangedPath[]
  query: string
  selectedPath: string | null
  single: boolean
  view: ViewId
}) {
  const needle = query.trim().toLowerCase()
  const { root, groups } = single ? { root: paths, groups: [] } : groupChangedPaths(paths)
  const rows = (items: ChangedPath[], nested: boolean) => items.map((path, index) => (
    <li key={path.path}>
      {nested && path.directory && path.directory !== items[index - 1]?.directory && (
        <div className="break-all px-2 pt-2 pb-0.5 pl-7 font-mono text-xs text-muted-foreground">
          <Highlight needle={needle} text={`${path.directory}/`} />
        </div>
      )}
      <ChangedPathRow
        needle={needle}
        nested={nested}
        onSelect={onSelect}
        path={path}
        selected={path.path === selectedPath}
        single={single}
        view={view}
      />
    </li>
  ))

  if (paths.length === 0) {
    return <p className="px-2 py-4 text-xs text-muted-foreground">No changed paths match.</p>
  }
  return (
    <ul aria-label="Changed paths" className={cn('p-1', LIST_CLASS)}>
      {rows(root, false)}
      {groups.map((group) => {
        const open = Boolean(needle) || openGroups.has(group.name)
        const visibility = countVisibility ? visibilitySummary(group.paths) : null
        return (
          <li key={group.name}>
            <button
              aria-expanded={open}
              aria-label={[
                `${group.name}/`,
                `${group.paths.length} ${group.paths.length === 1 ? 'file' : 'files'}`,
                ...(visibility ? [`${visibility.count} visibility ${visibility.count === 1 ? 'change' : 'changes'}`] : []),
              ].join(', ')}
              className="flex min-h-9 w-full items-center gap-1.5 rounded-sm px-2 text-left text-[13px] hover:bg-accent/70 focus-visible:outline-offset-[-2px] disabled:cursor-default"
              disabled={Boolean(needle)}
              onClick={() => onToggleGroup(group.name)}
              type="button"
            >
              <ChevronRight
                aria-hidden
                className={cn('size-3.5 shrink-0 text-muted-foreground transition-transform', open && 'rotate-90')}
              />
              <span className="min-w-0 flex-1 truncate font-medium">
                <Highlight needle={needle} text={`${group.name}/`} />
              </span>
              {visibility && (
                <span className="flex items-center gap-1 tabular-nums text-muted-foreground">
                  <VisibilityBadge compact visibility={visibility.label} />
                  {visibility.count}
                </span>
              )}
              <span className="w-8 text-right tabular-nums text-muted-foreground">{group.paths.length}</span>
            </button>
            {open && <ul className="pb-1">{rows(group.paths, true)}</ul>}
          </li>
        )
      })}
    </ul>
  )
}

export function ChangedPathsToolbarSkeleton() {
  return (
    <div className={TOOLBAR_CLASS}>
      {TOOLBAR_HEADING}
      <BlockSkeleton className="h-8 w-48" />
      <BlockSkeleton className="h-8 w-full max-w-sm" />
    </div>
  )
}

const CHANGED_PATH_SKELETON_ROWS = [
  { id: 'first', length: 'short' },
  { id: 'second', length: 'medium' },
  { id: 'third', length: 'short' },
  { id: 'fourth', length: 'long' },
  { id: 'fifth', length: 'medium' },
] as const

export function ChangedPathsSkeleton() {
  return (
    <div className="grid gap-2 py-3">
      {CHANGED_PATH_SKELETON_ROWS.map(({ id, length }) => (
        <TextSkeleton className="px-2" key={id} length={length} size="meta" />
      ))}
    </div>
  )
}

function ChangedPathRow({
  needle,
  nested,
  onSelect,
  path,
  selected,
  single,
  view,
}: {
  needle: string
  nested: boolean
  onSelect: (path: ChangedPath) => void
  path: ChangedPath
  selected: boolean
  single: boolean
  view: ViewId
}) {
  const kind = path.file?.kind
  const label = kind ?? 'Visibility'
  const openable = canOpenChangedPath(path)
  const latest = openable ? path.visibility.at(-1) : undefined
  const content: ReactNode = (
    <>
      <span
        className={cn(
          single ? 'shrink-0 font-medium' : 'w-3 shrink-0 text-center font-mono text-[11px] font-semibold',
          kind ? KIND_CLASS[kind] : 'text-muted-foreground',
        )}
      >
        {single ? label : <><span aria-hidden>{label[0]}</span><span className="sr-only">{label}</span></>}
      </span>
      <span className={cn('min-w-0 flex-1 wrap-anywhere', kind === 'Deleted' && 'text-muted-foreground line-through')}>
        <Highlight needle={needle} text={single ? path.path : path.name} />
      </span>
      {latest && <VisibilityBadge compact visibility={latest.new_label} />}
    </>
  )
  const rowClass = cn(
    'flex min-h-8 w-full items-center gap-2 rounded-sm py-1.5 pr-2 text-left text-[13px]',
    nested ? 'pl-7' : 'pl-2',
  )
  if (!openable) {
    return (
      <div className={cn(rowClass, 'flex-wrap text-muted-foreground')} title={`${path.path} · Visibility only`}>
        {content}
        <VisibilityTransitions changes={path.visibility} className="basis-full pl-5" view={view} />
      </div>
    )
  }
  return (
    <button
      aria-current={selected ? 'true' : undefined}
      className={cn(
        rowClass,
        'hover:bg-accent/70 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-ring',
        selected && 'bg-accent font-medium hover:bg-accent',
      )}
      onClick={() => onSelect(path)}
      title={`${path.path} · ${kind ?? 'Visibility only'}`}
      type="button"
    >
      {content}
    </button>
  )
}

function Highlight({ needle, text }: { needle: string; text: string }) {
  const start = needle ? text.toLowerCase().indexOf(needle) : -1
  if (start === -1) return text
  const end = start + needle.length
  return (
    <>
      {text.slice(0, start)}
      <mark className="rounded-sm bg-warning-soft text-foreground ring-1 ring-warning-border">{text.slice(start, end)}</mark>
      {text.slice(end)}
    </>
  )
}
