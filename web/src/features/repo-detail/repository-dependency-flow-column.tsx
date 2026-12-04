import type { ViewId } from '../../api/types.generated'
import { cn } from '../../lib/utils'
import type { ViewFlowItem } from './repository-dependency-closure-model'

export function FlowColumn({
  emptyText,
  flows,
  hint,
  maxCount,
  onSelectView,
  title,
  viewIds,
}: {
  emptyText: string
  flows: readonly ViewFlowItem[]
  hint: string
  maxCount: number
  onSelectView: (viewId: ViewId) => void
  title: string
  viewIds: ReadonlySet<string>
}) {
  return (
    <div className="min-w-0">
      <p className="text-xs font-semibold text-foreground">{title}</p>
      <p className="mb-2 text-xs text-muted-foreground">{hint}</p>
      {flows.length === 0 ? (
        <p className="text-xs text-muted-foreground">{emptyText}</p>
      ) : (
        <ul className="space-y-1">
          {flows.map((flow) => {
            const width = Math.max(8, Math.round((flow.edgeCount / maxCount) * 100))
            const barTone = flow.tone === 'anyone'
              ? 'bg-danger'
              : flow.tone === 'assigned'
                ? 'bg-warning'
                : 'bg-success'
            const valueTone = flow.tone === 'anyone'
              ? 'font-semibold text-danger-strong'
              : flow.tone === 'assigned'
                ? 'font-semibold text-warning-strong'
                : 'text-muted-foreground'
            return (
              <li key={`${flow.zoneId}:${flow.broken ? 'broken' : 'safe'}`}>
                {viewIds.has(flow.zoneId) ? (
                  <button
                    className="-mx-1.5 flex w-[calc(100%+0.75rem)] flex-col gap-1 rounded px-1.5 py-1 text-left transition-colors hover:bg-muted/60 focus-visible:outline-2 focus-visible:outline-ring"
                    onClick={() => onSelectView(flow.zoneId)}
                    type="button"
                  >
                    <FlowBar barTone={barTone} flow={flow} valueTone={valueTone} width={width} />
                  </button>
                ) : (
                  <span className="-mx-1.5 flex w-[calc(100%+0.75rem)] flex-col gap-1 px-1.5 py-1">
                    <FlowBar barTone={barTone} flow={flow} valueTone={valueTone} width={width} />
                  </span>
                )}
              </li>
            )
          })}
        </ul>
      )}
    </div>
  )
}

function FlowBar({ barTone, flow, valueTone, width }: {
  barTone: string
  flow: ViewFlowItem
  valueTone: string
  width: number
}) {
  return (
    <>
      <span className="flex items-baseline justify-between gap-2 text-xs">
        <span className="truncate text-foreground">{flow.zoneName}</span>
        <span className={cn('font-mono tabular-nums whitespace-nowrap', valueTone)}>
          {flow.edgeCount.toLocaleString()}{flow.broken ? ' broken' : ''}
        </span>
      </span>
      <span className="h-1 w-full overflow-hidden rounded-full bg-muted">
        <span className={cn('block h-full rounded-full', barTone)} style={{ width: `${width}%` }} />
      </span>
    </>
  )
}
