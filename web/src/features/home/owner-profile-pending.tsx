import { PageHeader } from '@/components/page-header'
import { ApplicationPendingShell } from '@/components/application-pending-shell'
import { TextSkeleton } from '@/components/ui/skeleton'

export function OwnerProfilePending({ owner }: { owner: string }) {
  return (
    <ApplicationPendingShell label={`Loading @${owner}`}>
      <div className="mx-auto max-w-[700px] py-8 lg:py-10">
        <PageHeader title={`@${owner}`} />
        <div className="mt-6 divide-y divide-border">
          {(['medium', 'short', 'long'] as const).map(length => (
            <div className="py-4" key={length}>
              <TextSkeleton length={length} size="title" />
              <TextSkeleton className="mt-1" length="medium" size="meta" />
            </div>
          ))}
        </div>
      </div>
    </ApplicationPendingShell>
  )
}
