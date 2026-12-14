import { SectionRows } from '@/components/section-rows'
import { Button } from '@/components/ui/button'
import { Link } from '@tanstack/react-router'
import { ArrowRight, ChevronDown, LoaderCircle, Plus } from 'lucide-react'
import type { ReactNode } from 'react'
import { TerminalPermissions } from './terminal-permissions'

export function SettingsLayout({ children }: { children: ReactNode }) {
  return (
    <>
      <h1 className="page-title">Account settings</h1>
      <SectionRows className="border-t border-border [overflow-wrap:anywhere]">{children}</SectionRows>
    </>
  )
}

export function SettingsSection({ children, description, id, title }: {
  children: ReactNode
  description?: ReactNode
  id: string
  title: string
}) {
  const headingId = `${id}-title`
  return (
    <section aria-labelledby={headingId} className="grid scroll-mt-6 gap-4 py-6 md:grid-cols-[28%_minmax(0,1fr)] md:gap-10 md:py-8" id={id}>
      <div>
        <h2 className="text-base font-semibold tracking-tight" id={headingId}>{title}</h2>
        {description && <div className="mt-2 text-sm leading-5 text-muted-foreground">{description}</div>}
      </div>
      <div className="min-w-0">{children}</div>
    </section>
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
    <SettingsSection
      description={(
        <div id="login-command-description">
          {onHide ? <TerminalPermissions /> : 'A one-time login command gives a terminal all your Scope permissions.'}
        </div>
      )}
      id="cli-access"
      title="Terminal sessions"
    >
      <Button
        aria-describedby="login-command-description"
        className="mb-4"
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
      {children}
    </SettingsSection>
  )
}

export function AccountDataSection({ onDelete }: { onDelete?: () => void }) {
  return (
    <SettingsSection
      description={(
        <Link className="inline-flex items-center gap-1 text-success-strong hover:underline" hash="how-long-it-is-kept" to="/privacy">
          Privacy and retention <ArrowRight aria-hidden className="size-3.5" />
        </Link>
      )}
      id="data"
      title="Account data"
    >
      <details className="group scroll-mt-20" id="delete-account">
        <summary className="flex min-h-6 w-fit cursor-pointer items-center gap-2 text-sm font-medium text-danger hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring pointer-coarse:min-h-11">
          Delete account <ChevronDown aria-hidden className="size-4 group-open:rotate-180" />
        </summary>
        <p className="my-3 max-w-[65ch] text-sm leading-6 text-muted-foreground">
          This ends your terminal sessions and permanently deletes every repository you own.
          Requests and discussions in other repositories stay under “Deleted user”.
        </p>
        <Button disabled={!onDelete} onClick={onDelete} size="sm" type="button" variant="destructive">
          Delete account…
        </Button>
      </details>
    </SettingsSection>
  )
}
