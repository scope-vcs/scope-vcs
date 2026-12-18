import { FileWorkbench } from '@/components/file-workbench'
import { PageRail, WorkbenchPane } from '@/components/page-header'
import { PendingSurface, useFirstLoadReveal } from '@/components/pending-surface'
import { cn } from '@/lib/utils'
import { BlockSkeleton } from '@/components/ui/skeleton'
import { CloneButton } from './repo-clone-dropdown'
import { useLocation } from '@tanstack/react-router'
import { useState } from 'react'
import {
  FileNavigatorSkeleton,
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
    <PageRail className="py-8 lg:py-10">
      <PendingSurface label="Loading repository">
        <div className="flex items-center justify-between gap-3">
          <BlockSkeleton className="h-8 w-44" />
          <BlockSkeleton className="h-7 w-24" />
        </div>
        <BlockSkeleton className="mt-4 h-6 w-96" />
        <div className="my-8 grid grid-cols-3 justify-items-center sm:my-10">
          {['files', 'requests', 'updates'].map(item => (
            <div className="flex flex-col items-center gap-2" key={item}>
              <BlockSkeleton className="size-12 rounded-xl sm:size-14" />
              <BlockSkeleton className="h-4 w-16 sm:h-5" />
            </div>
          ))}
        </div>
        <div className="border-b pb-2">
          <BlockSkeleton className="h-5 w-24" />
        </div>
      </PendingSurface>
    </PageRail>
  )
}

function RepositoryBrowserPending() {
  const [navigationOpen, setNavigationOpen] = useState(false)
  const repo = useLoadedRepoLayout()?.repo ?? null
  const firstLoad = useFirstLoadReveal()
  const [revealed, setRevealed] = useState(!firstLoad?.hidden)
  return (
    <WorkbenchPane className="flex h-[calc(100dvh-var(--app-topbar))] min-h-[30rem] flex-col px-(--app-inset)">
      <h1 className="sr-only">Code</h1>
      {!revealed && <output className="sr-only">Loading repository files</output>}
      <div
        className={cn('flex min-h-0 flex-1 flex-col', firstLoad?.className)}
        inert={!revealed}
        style={firstLoad?.style}
        onAnimationStart={(event) => {
          if (event.target === event.currentTarget) setRevealed(true)
        }}
      >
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
      </div>
    </WorkbenchPane>
  )
}
