import type { RepositoryMemberPermissions } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { resourceErrorMessage } from '@/lib/use-cached-resource'
import { ArrowRight, LoaderCircle, Send } from 'lucide-react'
import { useState } from 'react'
import { toast } from 'sonner'
import { notEmailedNotice } from './repo-invite-model'
import { MemberAccessSummary, PermissionEditor } from './repo-member-permissions'
import { useRepoLayout, useRepoViews } from './repo-layout-context'
import type { RepoCollaborationActions } from './repo-members-section'

export function InviteMemberDialog({
  createInvite,
  initialEmail,
  onClose,
}: {
  createInvite: RepoCollaborationActions['createInvite']
  initialEmail: string
  onClose: () => void
}) {
  const views = useRepoViews()
  const { repo } = useRepoLayout()
  const [email, setEmail] = useState(initialEmail)
  const [permissions, setPermissions] = useState<RepositoryMemberPermissions | null>(null)
  const [review, setReview] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [pending, setPending] = useState(false)

  async function send() {
    if (pending || !review || !permissions || !views.get(permissions.view)) return
    setError(null)
    setPending(true)
    try {
      const created = await createInvite({ email: email.trim(), permissions })
      if (created.email) toast.success(`Invitation created for ${created.invited_email}.`)
      else toast.warning(notEmailedNotice)
      onClose()
    } catch (error) {
      setError(resourceErrorMessage(error, 'Invitation could not be sent.'))
      setPending(false)
    }
  }

  return (
    <Dialog open onOpenChange={(open) => { if (!open && !pending) onClose() }}>
      <DialogContent className="[overflow-wrap:anywhere]">
        <DialogHeader>
          <DialogTitle>{review ? 'Review invitation' : 'Invite a member'}</DialogTitle>
          <DialogDescription>
            {review ? `Invite ${email.trim()} to ${repo.id}.` : `Choose what this person can read in ${repo.id}.`}
          </DialogDescription>
        </DialogHeader>
        {review && permissions ? (
          <>
            <MemberAccessSummary permissions={permissions} views={views} />
            <p className="text-muted-foreground">Access starts on acceptance. The invitation expires in 7 days.</p>
            {error && <p className="text-destructive" role="alert">{error}</p>}
            <div className="flex flex-wrap justify-between gap-2">
              <Button
                autoFocus
                disabled={pending}
                onClick={() => setReview(false)}
                size="sm"
                type="button"
                variant="secondary"
              >
                Edit access
              </Button>
              <Button disabled={pending} onClick={() => void send()} size="sm" type="button">
                {pending ? <LoaderCircle className="animate-spin" /> : <Send />}
                Send invitation
              </Button>
            </div>
          </>
        ) : (
          <form
            className="grid min-w-0 gap-4"
            onSubmit={(event) => {
              event.preventDefault()
              if (!permissions || !email.trim()) return
              setError(null)
              setReview(true)
            }}
          >
            <label className="grid gap-1.5 font-medium">
              Email address
              <Input
                autoComplete="off"
                autoFocus
                onChange={(event) => setEmail(event.target.value)}
                placeholder="teammate@example.com"
                required
                type="email"
                value={email}
              />
            </label>
            <PermissionEditor onChange={setPermissions} permissions={permissions} views={views} />
            <div className="flex flex-wrap justify-between gap-2">
              <Button onClick={onClose} size="sm" type="button" variant="ghost">Cancel</Button>
              <Button disabled={!permissions || !email.trim()} size="sm" type="submit">
                Review invitation <ArrowRight />
              </Button>
            </div>
          </form>
        )}
      </DialogContent>
    </Dialog>
  )
}
