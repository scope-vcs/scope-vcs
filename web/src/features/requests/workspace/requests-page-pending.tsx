import { PageContent } from '@/components/page-header'
import { PendingSurface } from '@/components/pending-surface'
import { TextSkeleton } from '@/components/ui/skeleton'
import './request-review.css'

export function RequestsPagePending() {
  return (
    <PendingSurface label="Loading requests">
      <PageContent className="request-review">
        <div className="review-tools"><h1 className="page-title">Requests</h1></div>
        <div className="review-split">
          <div>
            {[0, 1, 2, 3].map((row) => (
              <div className="grid gap-2 py-4" key={row}>
                <TextSkeleton length="long" />
                <TextSkeleton length="medium" size="meta" />
              </div>
            ))}
          </div>
          <div className="grid gap-4 py-4 max-[780px]:hidden">
            <TextSkeleton length="long" />
            <TextSkeleton length="medium" size="meta" />
            <TextSkeleton length="long" />
          </div>
        </div>
      </PageContent>
    </PendingSurface>
  )
}
