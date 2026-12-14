import type { RepoParams } from '@/api/types'
import type { HistoryEntrySummaryResponse, ViewId } from '@/api/types.generated'
import { formatUnixMonthDay } from '@/lib/date-format'
import { useHydrated } from '@/lib/use-hydrated'
import {
  barY,
  defineChart,
  ruleY,
  text,
  type ChartMarkStateContext,
  type ChartScale,
} from '@tanstack/charts'
import { decorative } from '@tanstack/charts/mark/decorative'
import { Chart } from '@tanstack/charts/react'
import { scaleBand } from '@tanstack/charts/scales/band'
import { useNavigate } from '@tanstack/react-router'
import { scaleSqrt } from 'd3-scale'
import { useMemo, useState } from 'react'
import {
  historyCommitTitle,
  historyEntryCountLabel,
  historyEntryKindLabel,
} from './history-row-labels'
import type { RepoViews } from '@/api/repo-views'
import { useRepoViews } from '@/features/repo-detail/repo-layout-context'
import type { ViewingAsSearch } from '@/features/repo-detail/viewing-as'

const BAR_FILL: Record<VisibilityDirection, string> = {
  entered: 'var(--success)',
  left: 'var(--border-strong)',
}

const LABEL_FILL = 'var(--foreground)'
const BELOW_LABEL_SPACE = 16

const isFocusedEntry = ({ datum, focus }: ChartMarkStateContext<VisibilityTimelineBar>) => datum.entry === focus.primary.datum.entry
const isOtherEntry = (context: ChartMarkStateContext<VisibilityTimelineBar>) => !isFocusedEntry(context)

export function VisibilityTimeline({
  entries,
  params,
  search,
  view,
}: {
  entries: readonly HistoryEntrySummaryResponse[]
  params: RepoParams
  search: ViewingAsSearch
  view: ViewId
}) {
  const hydrated = useHydrated()
  const navigate = useNavigate()
  const views = useRepoViews()
  const [focusedEntryId, setFocusedEntryId] = useState<string | null>(null)
  const definition = useMemo(
    () => visibilityTimelineDefinition(visibilityTimelineBars(entries), hydrated),
    [entries, hydrated],
  )
  const shown = Math.min(entries.length, VISIBILITY_TIMELINE_ENTRY_LIMIT)
  const focusedEntry = entries.find((entry) => entry.id === focusedEntryId)
  const detailEntry = focusedEntry ?? entries[0]

  return (
    <div className="grid gap-2">
      <Chart
        ariaLabel={`${shown} most recent visibility ${shown === 1 ? 'change' : 'changes'}, oldest to newest`}
        className="text-muted-foreground"
        definition={definition}
        height={136}
        onFocusChange={(point) => setFocusedEntryId(point?.datum.entry.id ?? null)}
        onSelect={(point) => {
          if (!point) return
          void navigate({
            params: { ...params, entryId: point.datum.entry.source_id },
            search,
            to: '/$owner/$repo/updates/$entryId',
          })
        }}
      />
      {detailEntry && (
        <TimelineEntryDetail entry={detailEntry} hydrated={hydrated} latest={!focusedEntry} view={view} views={views} />
      )}
    </div>
  )
}

function visibilityTimelineDefinition(bars: readonly VisibilityTimelineBar[], hydrated: boolean) {
  const dateLabels = new Map(bars.flatMap(({ entry }) => entry.occurred_at_unix === null
    ? []
    : [[entry.id, formatUnixMonthDay(entry.occurred_at_unix, hydrated)] as const]))
  const counts = bars.map((bar) => bar.signedCount)
  const entryId = (bar: VisibilityTimelineBar) => bar.entry.id
  const barKey = (bar: VisibilityTimelineBar) => `${bar.entry.id}:${bar.direction}`

  return defineChart({
    marks: [
      decorative(ruleY([0], { stroke: 'var(--border-strong)' })),
      barY(bars, {
        fill: (bar) => BAR_FILL[bar.direction],
        key: barKey,
        maxThickness: 28,
        radius: { end: 4 },
        states: [{ style: { opacity: 0.32 }, when: isOtherEntry }],
        x: entryId,
        y: 'signedCount',
      }),
      decorative(text(bars, {
        dy: (bar) => bar.signedCount < 0 ? 10 : -8,
        fill: (bar) => bar.labeled ? LABEL_FILL : 'transparent',
        fontSize: 11,
        fontWeight: 500,
        key: barKey,
        states: [
          { style: { fill: LABEL_FILL }, when: isFocusedEntry },
          { style: { fill: 'transparent' }, when: isOtherEntry },
        ],
        text: (bar) => Math.abs(bar.signedCount),
        x: entryId,
        y: 'signedCount',
      })),
    ],
    scales: {
      x: {
        axis: {
          line: false,
          ticks: { format: (id: string) => dateLabels.get(id) ?? '', size: 0, values: [...dateLabels.keys()] },
        },
        scale: () => scaleBand<string>().padding(0.28),
      },
      y: {
        axis: false,
        scale: countScale(Math.min(0, ...counts), Math.max(0, ...counts)),
      },
    },
    focus: 'nearest-x',
    focusRing: false,
  })
}

function countScale(min: number, max: number): ChartScale {
  return {
    id: 'y',
    resolve: ({ id, range: [bottom, top] }) => {
      const scale = scaleSqrt().domain([min, max]).range([min < 0 ? bottom - BELOW_LABEL_SPACE : bottom, top])
      return { bandwidth: 0, domain: [min, max], id, map: (value) => scale(Number(value)), ticks: [], type: 'sqrt' }
    },
  }
}

function TimelineEntryDetail({
  entry,
  hydrated,
  latest,
  view,
  views,
}: {
  entry: HistoryEntrySummaryResponse
  hydrated: boolean
  latest: boolean
  view: ViewId
  views: RepoViews
}) {
  return (
    <div className="grid gap-0.5 border-t border-border pt-2.5 text-xs text-muted-foreground">
      <div className="flex items-baseline gap-1.5">
        {latest && <span className="shrink-0 rounded border border-border px-1 text-[11px]">Latest</span>}
        <span className="min-w-0 flex-1 text-[13px] font-medium text-foreground wrap-anywhere">{historyCommitTitle(entry)}</span>
        {entry.occurred_at_unix !== null && (
          <span className="ml-1.5 shrink-0 tabular-nums">{formatUnixMonthDay(entry.occurred_at_unix, hydrated)}</span>
        )}
      </div>
      <span className="wrap-anywhere">{[historyEntryKindLabel(entry.kind), entry.author].filter(Boolean).join(' · ')}</span>
      <span className="wrap-anywhere tabular-nums">{historyEntryCountLabel(entry, view, views)}</span>
    </div>
  )
}

const VISIBILITY_TIMELINE_ENTRY_LIMIT = 50

type VisibilityDirection = 'entered' | 'left'

type VisibilityTimelineBar = {
  direction: VisibilityDirection
  entry: HistoryEntrySummaryResponse
  labeled: boolean
  signedCount: number
}

function visibilityTimelineBars(newestFirst: readonly HistoryEntrySummaryResponse[]): VisibilityTimelineBar[] {
  const oldestFirst = newestFirst.slice(0, VISIBILITY_TIMELINE_ENTRY_LIMIT).reverse()
  const bars = oldestFirst.flatMap(entryBars)
  const newest = oldestFirst.at(-1)
  const labeled = new Set([bars.find((bar) => bar.entry === newest), largestBar(bars)])
  return bars.map((bar) => ({ ...bar, labeled: labeled.has(bar) }))
}

function entryBars(entry: HistoryEntrySummaryResponse): VisibilityTimelineBar[] {
  const { entered_count: entered, left_count: left } = entry.visibility_summary
  return [
    ...entered > 0 ? [{ direction: 'entered' as const, entry, labeled: false, signedCount: entered }] : [],
    ...left > 0 ? [{ direction: 'left' as const, entry, labeled: false, signedCount: -left }] : [],
  ]
}

function largestBar(bars: readonly VisibilityTimelineBar[]) {
  return bars.reduce<VisibilityTimelineBar | undefined>(
    (largest, bar) => !largest || Math.abs(bar.signedCount) > Math.abs(largest.signedCount) ? bar : largest,
    undefined,
  )
}
