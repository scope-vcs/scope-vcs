import { PageRail, WorkbenchPane } from '@/components/page-header'
import { PendingSurface } from '@/components/pending-surface'
import { BlockSkeleton, TextSkeleton } from '@/components/ui/skeleton'
import type { ReactNode } from 'react'

export function RequestsPagePending({ children }: { children?: ReactNode }) {
  if (children) return <WorkbenchPane>{children}</WorkbenchPane>
  return (
    <PageRail className="min-h-dvh py-8 lg:py-10">
      <PendingSurface label="Loading requests">
        <div className="mb-5 flex items-center justify-between gap-3">
          <h1 className="page-title">Requests</h1>
          <BlockSkeleton className="size-8" />
        </div>
        <div className="mt-7 border-b pb-2">
          <TextSkeleton length="short" />
        </div>
        {(['long', 'medium', 'xlong'] as const).map(length => (
          <div className="flex min-h-12 items-center gap-3" key={length}>
            <BlockSkeleton className="size-4 shrink-0" />
            <TextSkeleton length={length} />
            <BlockSkeleton className="ml-auto h-4 w-16 shrink-0" />
          </div>
        ))}
      </PendingSurface>
    </PageRail>
  )
}
