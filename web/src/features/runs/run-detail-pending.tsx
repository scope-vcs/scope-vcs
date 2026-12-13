import { WorkbenchPane } from '@/components/page-header'
import { PendingSurface } from '@/components/pending-surface'
import { BlockSkeleton, TextSkeleton, type TextSkeletonLength } from '@/components/ui/skeleton'
import { RUN_PANE_CLASS } from './run-layout'

const PENDING_STEPS: { id: string; length: TextSkeletonLength }[] = [
  { id: 'first', length: 'medium' },
  { id: 'second', length: 'long' },
  { id: 'third', length: 'short' },
  { id: 'fourth', length: 'long' },
  { id: 'fifth', length: 'medium' },
]

export function RunDetailPagePending() {
  return (
    <PendingSurface label="Loading run details">
      <WorkbenchPane className={RUN_PANE_CLASS}>
        <header className="pb-5 pt-5 lg:pt-7">
          <div className="flex h-5 items-center justify-between">
            <TextSkeleton length="tiny" size="meta" />
            <BlockSkeleton className="h-4 w-28" />
          </div>
          <BlockSkeleton className="mt-4 h-8 w-36" />
          <TextSkeleton className="mt-1.5" length="medium" size="meta" />
        </header>
        <div className="flex min-h-12 items-center gap-2">
          <BlockSkeleton className="size-3.5 rounded-full" />
          <TextSkeleton length="short" />
        </div>
        {PENDING_STEPS.map((step) => (
          <div className="grid h-10 grid-cols-[0.875rem_0.875rem_minmax(0,1fr)_auto] items-center gap-2.5" key={step.id}>
            <span />
            <BlockSkeleton className="size-3.5 rounded-full" />
            <TextSkeleton length={step.length} />
            <TextSkeleton length="tiny" size="meta" />
          </div>
        ))}
      </WorkbenchPane>
    </PendingSurface>
  )
}
