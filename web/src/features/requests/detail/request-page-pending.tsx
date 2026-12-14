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
    <PendingSurface label="Loading request">
      <div className="grid min-w-0 gap-3 py-5 pl-(--review-indent)">
        <TextSkeleton length="long" size="heading" />
        <TextSkeleton length="medium" size="meta" />
        <TextSkeleton length="xlong" />
        <BlockSkeleton className="h-8 w-32 rounded-md" />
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
