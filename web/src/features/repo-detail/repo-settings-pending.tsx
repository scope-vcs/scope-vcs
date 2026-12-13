import { PageContent } from '@/components/page-header'
import { PendingSurface } from '@/components/pending-surface'
import { TextSkeleton } from '@/components/ui/skeleton'

export function RepoSettingsPending() {
  return (
    <PendingSurface label="Loading repository settings">
      <PageContent>
        <h1 className="page-title">Views and access</h1>
        <div className="mt-4">
          {['first', 'second'].map((row) => (
            <div className="space-y-2 py-3" key={row}>
              <TextSkeleton length="short" />
              <TextSkeleton length="medium" size="meta" />
            </div>
          ))}
        </div>
      </PageContent>
    </PendingSurface>
  )
}
