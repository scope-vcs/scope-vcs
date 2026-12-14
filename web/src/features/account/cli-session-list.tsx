import { DestructiveActionDialog } from '@/components/destructive-action-dialog'
import { AbsoluteTimestamp } from '@/components/timestamp'
import { Button } from '@/components/ui/button'
import { LoaderCircle } from 'lucide-react'
import { useState } from 'react'
import type { CliSessionResponse } from '@/api/types.generated'

function sessionName(session: CliSessionResponse) {
  return `${session.label} · ${session.id.slice(-8)}`
}

export function CliSessionList({
  pending,
  revokeSession,
  sessions,
}: {
  pending: ReadonlySet<string>
  revokeSession: (sessionId: string) => void
  sessions: CliSessionResponse[]
}) {
  const [confirmSession, setConfirmSession] = useState<CliSessionResponse | null>(null)

  if (sessions.length === 0) {
    return <p className="text-sm text-muted-foreground">No active terminal sessions.</p>
  }

  return (
    <>
      <ul className="divide-y divide-border">
        {sessions.map((session) => (
          <li className="flex flex-wrap items-center justify-between gap-3 py-4 last:pb-0" key={session.id}>
            <div className="min-w-0 flex-[1_1_12rem]">
              <div className="text-sm font-semibold leading-5">
                {sessionName(session)}
              </div>
              <div className="mt-1 flex flex-wrap gap-x-3 gap-y-1 text-xs leading-4 text-muted-foreground">
                {session.last_used_at_unix ? (
                  <AbsoluteTimestamp prefix="Last used " value={session.last_used_at_unix} />
                ) : <span>Never used</span>}
                <AbsoluteTimestamp prefix="Created " value={session.created_at_unix} />
                <AbsoluteTimestamp prefix="Expires " value={session.expires_at_unix} />
              </div>
            </div>
            <Button
              aria-label={`Revoke ${sessionName(session)}`}
              disabled={pending.has(session.id)}
              onClick={() => setConfirmSession(session)}
              size="sm"
              type="button"
              variant="destructive"
            >
              {pending.has(session.id) && <LoaderCircle className="animate-spin" />}
              Revoke
            </Button>
          </li>
        ))}
      </ul>
      <DestructiveActionDialog
        confirmLabel="Revoke session"
        description="This terminal will lose access to Scope immediately. Other sessions will stay signed in."
        onConfirm={() => {
          if (confirmSession) {
            revokeSession(confirmSession.id)
            setConfirmSession(null)
          }
        }}
        onOpenChange={(open) => {
          if (!open && !pending.has(confirmSession?.id ?? '')) setConfirmSession(null)
        }}
        open={Boolean(confirmSession)}
        pending={Boolean(confirmSession && pending.has(confirmSession.id))}
        subject={confirmSession ? sessionName(confirmSession) : ''}
        title="Revoke terminal session?"
      />
    </>
  )
}
