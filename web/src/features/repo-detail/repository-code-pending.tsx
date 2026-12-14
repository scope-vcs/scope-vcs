import { FileWorkbench } from '@/components/file-workbench'
import { PageRail, WorkbenchPane } from '@/components/page-header'
import { PendingSurface } from '@/components/pending-surface'
import { BlockSkeleton } from '@/components/ui/skeleton'
import { CloneButton } from './repo-clone-dropdown'
import { useLocation } from '@tanstack/react-router'
import { useState } from 'react'
import {
  FileNavigatorSkeleton,
  ReadmeSkeleton,
  SourceCodeSkeleton,
  SourceTabStripSkeleton,
} from './repository-code-skeletons'
import { useLoadedRepoLayout } from './repo-layout-context'
import { RepositoryLatestActivityPending } from './repository-latest-activity'

export function RepositoryCodePending() {
  const onCodePage = useLocation({
    select: ({ pathname }) => pathname.split('/').filter(Boolean)[2] === 'code',
  })
  return onCodePage ? <RepositoryBrowserPending /> : <RepositoryHomePending />
}

function RepositoryHomePending() {
  return (
    <PageRail>
      <div className="flex h-16 items-center justify-between">
        <BlockSkeleton className="h-6 w-20" />
        <BlockSkeleton className="h-8 w-44" />
      </div>
      <PendingSurface className="min-h-[220px]" label="Loading repository README">
        <ReadmeSkeleton />
      </PendingSurface>
    </PageRail>
  )
}

function RepositoryBrowserPending() {
  const [navigationOpen, setNavigationOpen] = useState(false)
  const repo = useLoadedRepoLayout()?.repo ?? null
  return (
    <WorkbenchPane className="flex h-[calc(100dvh-var(--app-topbar))] min-h-[30rem] flex-col px-(--app-inset)">
      <h1 className="sr-only">Code</h1>
      <div className="flex min-h-16 flex-wrap items-center gap-x-4 gap-y-2 py-3">
        <BlockSkeleton className="mr-auto h-8 w-24" />
        {repo?.lifecycle_state !== 'AwaitingFirstPush' && (
          <div className="order-last min-w-0 basis-full md:order-none md:flex-1">
            <RepositoryLatestActivityPending />
          </div>
        )}
        <CloneButton disabled />
      </div>
      <FileWorkbench
        className="flex-1 border-t border-border"
        navigationOpen={navigationOpen}
        onNavigationOpenChange={setNavigationOpen}
        selectedPath={null}
      >
        <div className="min-h-full min-w-0 bg-muted/40 py-3">
          <PendingSurface className="min-h-[220px]" label="Loading repository files">
            <FileNavigatorSkeleton />
          </PendingSurface>
        </div>
        <div>
          <SourceTabStripSkeleton />
          <PendingSurface className="min-h-[220px]" label="Loading repository introduction">
            <SourceCodeSkeleton />
          </PendingSurface>
        </div>
      </FileWorkbench>
    </WorkbenchPane>
  )
}
