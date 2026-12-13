import { WorkbenchBar, WorkbenchBody, WorkbenchPane } from '@/components/page-header'
import { PendingSurface } from '@/components/pending-surface'
import { BlockSkeleton, TextSkeleton, type TextSkeletonLength } from '@/components/ui/skeleton'
import { RUN_REFERENCE_CLASS, RUN_REVISION_CLASS, RUN_ROW_CLASS, RUN_ROW_TIMESTAMP_CLASS } from './run-layout'

const RUN_LENGTHS: TextSkeletonLength[] = ['medium', 'short', 'long', 'medium', 'medium']
const PENDING_RUNS = Array.from({ length: 16 }, (_, row) => ({
  id: `run-${row}`,
  length: RUN_LENGTHS[row % RUN_LENGTHS.length],
}))
const PENDING_ACTIONS = (
  <div className="flex flex-wrap items-center gap-2">
    <BlockSkeleton className="h-8 w-36" />
    <BlockSkeleton className="h-8 w-16" />
  </div>
)

export function RunsPagePending() {
  return (
    <PendingSurface label="Loading runs">
      <WorkbenchPane>
        <WorkbenchBar page actions={PENDING_ACTIONS} title="Runs" />
        <WorkbenchBody>
          <div className="pt-3">
            <RunsSkeleton />
          </div>
        </WorkbenchBody>
      </WorkbenchPane>
    </PendingSurface>
  )
}

export function RunsSkeleton() {
  return (
    <ul aria-busy="true" aria-label="Loading runs">
      {PENDING_RUNS.map((run) => (
        <li className={RUN_ROW_CLASS} key={run.id}>
          <BlockSkeleton className="size-3.5 rounded-full" />
          <TextSkeleton length="short" />
          <TextSkeleton className={RUN_REFERENCE_CLASS} length={run.length} size="meta" />
          <TextSkeleton className={RUN_REVISION_CLASS} length="short" size="meta" />
          <TextSkeleton className="ml-auto" length="tiny" size="meta" />
          <span className={RUN_ROW_TIMESTAMP_CLASS}>
            <TextSkeleton className="ml-auto" length="short" size="meta" />
          </span>
        </li>
      ))}
    </ul>
  )
}
