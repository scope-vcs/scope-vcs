import { PageHeader } from '@/components/page-header'
import { ApplicationPendingShell } from '@/components/application-pending-shell'
import { TextSkeleton } from '@/components/ui/skeleton'

export function OwnerProfilePending({ owner }: { owner: string }) {
  return (
    <ApplicationPendingShell label={`Loading @${owner}`}>
      <div className="py-8 lg:py-10">
        <PageHeader title={`@${owner}`} />
        <div className="mt-6 divide-y divide-border border-t border-border">
          {(['medium', 'short', 'long'] as const).map(length => (
            <div className="py-5" key={length}>
              <TextSkeleton length={length} size="title" />
              <TextSkeleton className="mt-1" length="medium" size="meta" />
            </div>
          ))}
        </div>
      </div>
    </ApplicationPendingShell>
  )
}
