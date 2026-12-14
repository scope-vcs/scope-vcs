import { PendingSurface } from '@/components/pending-surface'
import {
  BlockSkeleton,
  TextSkeleton,
  LineSkeleton,
  type LineSkeletonLength,
} from '@/components/ui/skeleton'
import { useParams } from '@tanstack/react-router'
import { REQUEST_DISCUSSION_CONTENT_CLASS } from './request-content-layout'
import { ChildRoutesPending } from '@/components/child-routes-pending'
import { RequestChangesBodyPending } from '../changes/request-changes-body-pending'
import { RequestChangesScreen } from '../changes/request-changes-screen'
import './request-detail.css'

const PENDING_THREADS: { id: string; length: LineSkeletonLength }[] = [
  { id: 'first', length: 'long' },
  { id: 'second', length: 'medium' },
  { id: 'third', length: 'long' },
]

export function RequestDetailPagePending() {
  return (
    <PendingSurface label="Loading request">
      <div className="w-full">
        <header className="request-detail-header px-(--app-inset) pb-2 pt-3 min-[701px]:pt-6">
          <TextSkeleton className="mb-3 py-1 min-[701px]:hidden" length="short" size="meta" />
          <TextSkeleton length="xlong" size="heading" />
          <div className="request-detail-header-facts">
            <TextSkeleton className="h-5 py-1" length="medium" size="meta" />
            <BlockSkeleton className="h-8 w-32" />
          </div>
          <BlockSkeleton className="mt-3 h-11 w-full" />
        </header>
        <div className="min-w-0 pt-4">
          <section className="min-w-0 border-b border-border px-(--app-inset) pb-5">
            <TextSkeleton className="h-6 py-1" length="xlong" />
          </section>
          <div className="min-w-0">
            <ChildRoutesPending
              below="/$owner/$repo/requests/$requestId/_discussion"
              fallback={<DiscussionSkeleton />}
            />
          </div>
        </div>
      </div>
    </PendingSurface>
  )
}

export function RequestDiscussionPending() {
  return (
    <PendingSurface label="Loading request discussion">
      <DiscussionSkeleton />
    </PendingSurface>
  )
}

export function RequestChangesPending() {
  const params = useParams({ from: '/$owner/$repo/requests/$requestId' })
  return (
    <RequestChangesScreen
      params={params}
      revisions={null}
      selectedRevisionId={null}
      title={<TextSkeleton length="long" size="meta" />}
    >
      <RequestChangesBodyPending />
    </RequestChangesScreen>
  )
}

function DiscussionSkeleton() {
  return (
    <section className="divide-y divide-border px-(--app-inset)">
      {PENDING_THREADS.map((thread) => (
        <article className="py-5" key={thread.id}>
          <div className="flex items-center gap-2">
            <BlockSkeleton className="size-7 rounded-full" />
            <TextSkeleton length="short" size="meta" />
          </div>
          <div className={`mt-4 space-y-2 ${REQUEST_DISCUSSION_CONTENT_CLASS}`}>
            <LineSkeleton length={thread.length} />
            <LineSkeleton length="medium" />
          </div>
        </article>
      ))}
    </section>
  )
}
