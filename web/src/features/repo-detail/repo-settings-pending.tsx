import { PageContent } from '@/components/page-header'
import { PendingSurface } from '@/components/pending-surface'
import { TextSkeleton } from '@/components/ui/skeleton'

export function RepoSettingsPending() {
  return (
    <PendingSurface label="Loading repository settings">
      <PageContent className="grid gap-y-6 lg:grid-cols-[10rem_minmax(0,1fr)] lg:gap-x-14">
        <header>
          <h1 className="page-title">Settings</h1>
          <div className="mt-3 flex h-10 items-center gap-4 lg:mt-5 lg:h-auto lg:flex-col lg:items-start">
            <TextSkeleton length="short" size="meta" />
            <TextSkeleton length="tiny" size="meta" />
            <TextSkeleton length="tiny" size="meta" />
          </div>
        </header>
        <div>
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
