import { PageContent } from '@/components/page-header'
import { PendingSurface } from '@/components/pending-surface'
import { TextSkeleton } from '@/components/ui/skeleton'

export function RepoSettingsPending() {
  return (
    <PendingSurface label="Loading repository settings">
      <PageContent className="max-w-3xl">
        <h1 className="text-2xl font-semibold tracking-tight sm:text-3xl">Views and access</h1>
        <TextSkeleton className="mt-2" length="medium" />
        <div className="mt-5 divide-y divide-border border-y border-border">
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
