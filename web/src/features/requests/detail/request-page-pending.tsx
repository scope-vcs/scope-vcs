import { PendingSurface } from '@/components/pending-surface'
import {
  BlockSkeleton,
  TextSkeleton,
  LineSkeleton,
  type LineSkeletonLength,
} from '@/components/ui/skeleton'
import { useParams } from '@tanstack/react-router'
import { REQUEST_DISCUSSION_CONTENT_CLASS } from './request-content-layout'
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
    <PendingSurface className="min-h-dvh" label="Loading request">
      <header className="request-detail-header px-(--app-inset) pb-2">
        <div className="flex items-center justify-between gap-3 pt-3 pb-4">
          <BlockSkeleton className="h-8 w-20 pointer-coarse:h-11" />
          <BlockSkeleton className="size-8 pointer-coarse:h-11" />
        </div>
        <TextSkeleton length="xlong" size="heading" />
        <TextSkeleton className="mt-2" length="medium" size="meta" />
      </header>
      <div className="space-y-2 px-(--app-inset) py-5">
        <LineSkeleton length="long" />
        <LineSkeleton length="medium" />
      </div>
      <DiscussionSkeleton />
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
    <section className="request-section shadow-[inset_0_1px_var(--border)]">
      {PENDING_THREADS.map((thread) => (
        <article className="py-5" key={thread.id}>
          <div className="flex items-center gap-2">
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
