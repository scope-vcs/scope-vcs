import { parseRepoInviteTokenInput } from '@/api/repo-inputs'
import { acceptRepoInviteForRequest, loadRepoInviteForRequest } from '@/api/repo-settings'
import { PageHeader } from '@/components/page-header'
import { ApplicationPendingShell } from '@/components/application-pending-shell'
import { BlockSkeleton, TextSkeleton } from '@/components/ui/skeleton'
import { InvitePage } from '@/features/invites/invite-page'
import { createFileRoute } from '@tanstack/react-router'
import { createServerFn } from '@tanstack/react-start'

const loadInvite = createServerFn({ method: 'GET' })
  .validator(parseRepoInviteTokenInput)
  .handler(({ data }) => loadRepoInviteForRequest(data))

const acceptInvite = createServerFn({ method: 'POST' })
  .validator(parseRepoInviteTokenInput)
  .handler(({ data }) => acceptRepoInviteForRequest(data))

export const Route = createFileRoute('/invites/$token')({
  loader: ({ params }) => loadInvite({ data: params }),
  pendingComponent: InvitePending,
  component: InviteRoute,
})

function InvitePending() {
  return (
    <ApplicationPendingShell
      contextLabel="Repository invite"
      label="Loading repository invite"
    >
      <div className="mx-auto max-w-2xl py-8 lg:py-10">
        <PageHeader title="Repository invite" />
        <TextSkeleton className="mt-3" length="medium" />
        <div className="my-6 divide-y divide-border border-y border-border">
          {['view', 'changes', 'visibility'].map((key) => (
            <div className="py-3" key={key}>
              <TextSkeleton length="medium" />
            </div>
          ))}
        </div>
        <BlockSkeleton className="h-9 w-32" />
      </div>
    </ApplicationPendingShell>
  )
}

function InviteRoute() {
  const invite = Route.useLoaderData()
  const params = Route.useParams()
  return (
    <InvitePage
      acceptInvite={(input) => acceptInvite({ data: input })}
      invite={invite}
      token={params.token}
    />
  )
}
