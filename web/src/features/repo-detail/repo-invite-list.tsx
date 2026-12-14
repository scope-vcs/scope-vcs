import type { RepositoryInviteResponse } from '@/api/types.generated'
import { CopyableCodeBlock } from '@/components/copyable-code-block'
import { cn } from '@/lib/utils'
import { Button } from '@/components/ui/button'
import { LoaderCircle, Send } from 'lucide-react'
import { useState } from 'react'
import { toast } from 'sonner'
import { writeClipboard } from '@/lib/clipboard'
import { RemovableRowList, RemoveButton, type RowActions } from './removable-row-list'
import { emailActionLabel, invitationDetail } from './repo-invite-model'
import { permissionSummaryText } from './repo-member-permission-model'
import { useRepoViews } from './repo-layout-context'
import type { RepoCollaborationActions } from './repo-members-section'

export function InvitationList({
  actions: { createInviteLink, deleteInvite, sendInviteEmail },
  invites,
  renew,
}: {
  actions: RepoCollaborationActions
  invites: RepositoryInviteResponse[]
  renew?: (email: string) => void
}) {
  const [uncopiedLink, setUncopiedLink] = useState<string | null>(null)
  const views = useRepoViews()

  async function copyNewLink(inviteId: string) {
    setUncopiedLink(null)
    const { invite_url } = await createInviteLink(inviteId)
    if (await writeClipboard(invite_url)) toast.success('New link copied. Earlier links still work.')
    else setUncopiedLink(invite_url)
  }

  async function sendEmail(invite: RepositoryInviteResponse) {
    await sendInviteEmail(invite.id)
    toast.success(`Sending the invitation to ${invite.invited_email} again. Earlier links still work.`)
  }

  return (
    <>
      <RemovableRowList
        confirm={{
          confirmLabel: 'Revoke invitation',
          description: 'Every link for this invitation will stop working immediately. You can send a new invitation later.',
          subject: (invite) => invite.invited_email,
          title: 'Revoke this invitation?',
        }}
        fallbackError="Invitation update failed."
        itemId={(invite) => invite.id}
        items={invites}
        onRemove={(invite) => deleteInvite(invite.id)}
        renderRow={(invite, actions) => (
          <>
            <div className="min-w-0">
              <div className="flex flex-wrap items-baseline gap-x-3 font-medium leading-5">
                {invite.invited_email}
                <span className={cn('text-xs', invite.state === 'Pending' ? 'text-warning-strong' : 'text-muted-foreground')}>
                  {invite.state}
                </span>
              </div>
              <div className="leading-5 text-muted-foreground">
                {permissionSummaryText(invite.permissions, views)}
              </div>
              <div className="leading-5 text-muted-foreground">
                {invitationDetail(invite)}
              </div>
            </div>
            <div className="flex shrink-0 flex-wrap items-center gap-2">
              <InvitationActions
                actions={actions}
                copyNewLink={copyNewLink}
                invite={invite}
                sendEmail={sendEmail}
                renew={renew}
              />
            </div>
          </>
        )}
        rowClassName="flex flex-col gap-2 py-3 text-sm first:pt-0 md:flex-row md:items-center md:justify-between"
      />
      {uncopiedLink && (
        <div className="mt-3 space-y-2">
          <p className="text-sm text-muted-foreground">
            The browser blocked the clipboard. Copy the new link from here.
          </p>
          <CopyableCodeBlock copyLabel="Copy invitation link" value={uncopiedLink} />
        </div>
      )}
    </>
  )
}

function InvitationActions({
  actions,
  copyNewLink,
  invite,
  sendEmail,
  renew,
}: {
  actions: RowActions
  copyNewLink: (inviteId: string) => Promise<void>
  invite: RepositoryInviteResponse
  sendEmail: (invite: RepositoryInviteResponse) => Promise<void>
  renew?: (email: string) => void
}) {
  if (invite.state !== 'Pending') {
    return (
      <Button
        disabled={!renew}
        onClick={() => renew?.(invite.invited_email)}
        size="sm"
        type="button"
        variant="secondary"
      >
        {actions.pending ? <LoaderCircle className="size-3.5 animate-spin" /> : <Send className="size-3.5" />}
        <span>Invite again</span>
      </Button>
    )
  }

  return (
    <>
      <Button
        disabled={actions.pending || invite.email?.state === 'queued'}
        onClick={() => actions.run(() => sendEmail(invite))}
        size="sm"
        type="button"
        variant="secondary"
      >
        {emailActionLabel(invite)}
      </Button>
      <Button
        disabled={actions.pending}
        onClick={() => actions.run(() => copyNewLink(invite.id))}
        size="sm"
        type="button"
        variant="secondary"
      >
        Copy link
      </Button>
      <RemoveButton label="Revoke" onClick={actions.remove} pending={actions.pending} />
    </>
  )
}
