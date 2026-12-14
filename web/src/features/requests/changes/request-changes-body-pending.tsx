import { PendingSurface } from '@/components/pending-surface'
import { TextSkeleton } from '@/components/ui/skeleton'
import { DiffSkeleton } from '@/features/review/diff-skeleton'

export function RequestChangesBodyPending() {
  return (
    <PendingSurface label="Loading request changes">
      <div className="grid min-w-0 gap-4 px-(--app-inset) pt-2">
        <TextSkeleton length="medium" size="meta" />
        <TextSkeleton length="short" />
        <DiffSkeleton />
      </div>
    </PendingSurface>
  )
}
