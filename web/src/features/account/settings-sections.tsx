import { Button } from '@/components/ui/button'
import { Link } from '@tanstack/react-router'
import { ChevronDown, ChevronRight } from 'lucide-react'
import type { ReactNode } from 'react'
import { ProfileSection } from './profile-section'

export function SettingsLayout({ children }: { children: ReactNode }) {
  return (
    <div className="mx-auto max-w-[700px] space-y-8 [overflow-wrap:anywhere]">
      <ProfileSection />
      {children}
    </div>
  )
}

export function CliAccessSection({ action, children }: { action: ReactNode; children: ReactNode }) {
  return (
    <section aria-labelledby="cli-access-title" className="scroll-mt-8" id="cli-access">
      <div className="mb-3 flex flex-wrap items-center justify-between gap-3">
        <h2 className="text-lg font-semibold tracking-tight" id="cli-access-title">Terminal sessions</h2>
        {action}
      </div>
      <p className="mb-4 text-[13px] leading-5 text-muted-foreground">
        Run <code>scope login</code> in a terminal or create a one-time login command for a trusted agent or remote shell.
      </p>
      {children}
    </section>
  )
}

export function AccountDataSection({ onDelete }: { onDelete?: () => void }) {
  return (
    <section aria-labelledby="data-title">
      <h2 className="mb-3 text-lg font-semibold tracking-tight" id="data-title">Account data</h2>
      <Link className="flex items-center justify-between gap-3 border-y border-border py-4 hover:bg-muted" hash="how-long-it-is-kept" to="/privacy">
        <span className="text-sm font-medium">
          Privacy and retention
          <span className="mt-1 block text-[13px] font-normal text-muted-foreground">See how long Scope keeps your data.</span>
        </span>
        <ChevronRight aria-hidden className="size-4 shrink-0" />
      </Link>
      <details className="group scroll-mt-8 border-b border-border" id="delete-account">
        <summary className="flex cursor-pointer items-center gap-2 py-4 text-sm font-medium text-danger">
          Delete account <ChevronDown aria-hidden className="size-4 group-open:rotate-180" />
        </summary>
        <p className="mb-3 text-sm leading-6 text-muted-foreground">
          Deleting your account permanently removes your terminal sessions and repositories.
          Requests and discussions in other repositories stay under “Deleted user”.
        </p>
        <Button className="mb-4" disabled={!onDelete} onClick={onDelete} size="sm" type="button" variant="destructive">
          Delete account…
        </Button>
      </details>
    </section>
  )
}
