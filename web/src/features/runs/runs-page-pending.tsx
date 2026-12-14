import { PendingSurface } from '@/components/pending-surface'
import { BlockSkeleton, TextSkeleton, type TextSkeletonLength } from '@/components/ui/skeleton'
import {
  RUN_DURATION_CLASS,
  RUN_EVENT_CLASS,
  RUN_REFERENCE_CLASS,
  RUN_ROW_CLASS,
  RUN_TIMESTAMP_CLASS,
  RunsLayout,
  RunsList,
} from './run-layout'

const RUN_LENGTHS: TextSkeletonLength[] = ['medium', 'short', 'long', 'medium', 'medium']
const PENDING_RUNS = Array.from({ length: 12 }, (_, row) => ({
  id: `run-${row}`,
  length: RUN_LENGTHS[row % RUN_LENGTHS.length],
}))

export function RunsPagePending() {
  return (
    <PendingSurface label="Loading runs">
      <RunsLayout actions={<BlockSkeleton className="h-8 w-40" />}>
        <RunsSkeleton />
      </RunsLayout>
    </PendingSurface>
  )
}

export function RunsSkeleton() {
  return (
    <RunsList pending>
      {PENDING_RUNS.map((run) => (
        <li className={RUN_ROW_CLASS} key={run.id}>
          <TextSkeleton length="short" />
          <span className={RUN_REFERENCE_CLASS}><TextSkeleton length={run.length} size="meta" /></span>
          <span className={RUN_EVENT_CLASS}><TextSkeleton length="short" size="meta" /></span>
          <span className={RUN_DURATION_CLASS}><TextSkeleton className="ml-auto" length="tiny" size="meta" /></span>
          <span className={RUN_TIMESTAMP_CLASS}><TextSkeleton className="ml-auto" length="short" size="meta" /></span>
        </li>
      ))}
    </RunsList>
  )
}
