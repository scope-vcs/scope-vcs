import { Button } from '@/components/ui/button'
import { Link } from '@tanstack/react-router'
import { ArrowRight, ChevronDown, LoaderCircle, Plus } from 'lucide-react'
import type { ReactNode } from 'react'
import { ProfileSection } from './profile-section'
import { TerminalPermissions } from './terminal-permissions'

export function SettingsLayout({ children }: { children: ReactNode }) {
  return (
    <div className="space-y-8 [overflow-wrap:anywhere]">
      <ProfileSection />
      {children}
    </div>
  )
}

export function CliAccessSection({ children, creating = false, onCreate, onHide }: {
  children: ReactNode
  creating?: boolean
  onCreate?: () => void
  onHide?: () => void
}) {
  const onCommand = onHide ?? onCreate
  return (
    <section aria-labelledby="cli-access-title" className="scroll-mt-20" id="cli-access">
      <div className="mb-3 flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0 flex-[1_1_20rem]">
          <h2 className="text-base font-semibold tracking-tight" id="cli-access-title">Terminal sessions</h2>
          <div className="mt-1 max-w-[65ch] text-sm leading-5 text-muted-foreground" id="login-command-description">
            {onHide ? <TerminalPermissions /> : 'A one-time login command gives a terminal all your Scope permissions.'}
          </div>
        </div>
        <Button
          aria-describedby="login-command-description"
          disabled={creating || !onCommand}
          onClick={onCommand}
          size="sm"
          type="button"
          variant="secondary"
        >
          {onHide ? 'Hide command' : (
            <>
              {creating ? <LoaderCircle className="animate-spin" /> : <Plus />}
              New login command
            </>
          )}
        </Button>
      </div>
      {children}
    </section>
  )
}

export function AccountDataSection({ onDelete }: { onDelete?: () => void }) {
  return (
    <section aria-labelledby="data-title">
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
        <h2 className="text-base font-semibold tracking-tight" id="data-title">Account data</h2>
        <Link className="inline-flex items-center gap-1 text-sm text-success-strong hover:underline" hash="how-long-it-is-kept" to="/privacy">
          Privacy and retention <ArrowRight aria-hidden className="size-3.5" />
        </Link>
      </div>
      <details className="group mt-2 scroll-mt-20" id="delete-account">
        <summary className="flex min-h-11 w-fit cursor-pointer items-center gap-2 text-sm font-medium text-danger hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring">
          Delete account <ChevronDown aria-hidden className="size-4 group-open:rotate-180" />
        </summary>
        <p className="mb-3 max-w-[65ch] text-sm leading-6 text-muted-foreground">
          This ends your terminal sessions and permanently deletes every repository you own.
          Requests and discussions in other repositories stay under “Deleted user”.
        </p>
        <Button className="mb-4" disabled={!onDelete} onClick={onDelete} size="sm" type="button" variant="destructive">
          Delete account…
        </Button>
      </details>
    </section>
  )
}
