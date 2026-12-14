import { PanelState } from '@/components/empty-state'
import { FileWorkbench } from '@/components/file-workbench'
import { TextSkeleton } from '@/components/ui/skeleton'
import { useState } from 'react'
import { ChangedPathsSkeleton, ChangedPathsToolbarSkeleton } from './changed-paths-navigator'

export function UpdateDetailSkeleton() {
  const [navigationOpen, setNavigationOpen] = useState(true)
  return (
    <div className="min-w-0">
      <div className="border-b border-border pt-2 pb-5 sm:pt-4 sm:pb-6">
        <TextSkeleton length="long" size="title" />
        <TextSkeleton className="mt-1.5" length="medium" size="meta" />
      </div>
      <ChangedPathsToolbarSkeleton />
      <FileWorkbench
        navigationOpen={navigationOpen}
        onNavigationOpenChange={setNavigationOpen}
        selectedPath={null}
      >
        <ChangedPathsSkeleton />
        <PanelState><TextSkeleton length="medium" /></PanelState>
      </FileWorkbench>
    </div>
  )
}
