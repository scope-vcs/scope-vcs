import { parseRepoInviteTokenInput } from '@/api/repo-inputs'
import { acceptRepoInviteForRequest, loadRepoInviteForRequest } from '@/api/repo-settings'
import { PageHeader } from '@/components/page-header'
import { ApplicationPendingShell } from '@/components/application-pending-shell'
import { BlockSkeleton, TextSkeleton } from '@/components/ui/skeleton'
import { accessColumns } from '@/features/auth/access-layout'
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
      <div className={`${accessColumns} py-8 lg:pt-[10vh]`}>
        <PageHeader title="Repository invite" />
        <div>
          {['view', 'changes', 'visibility'].map((key) => (
            <div className="py-3" key={key}>
              <TextSkeleton length="medium" />
            </div>
          ))}
          <BlockSkeleton className="mt-6 h-9 w-32" />
        </div>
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
