import { Button } from '@/components/ui/button'
import { Link } from '@tanstack/react-router'
import { BookOpen, UserPlus, type LucideIcon } from 'lucide-react'
import type { ReactNode } from 'react'

export function SettingsSection({
  action,
  children,
  id,
  title,
}: {
  action?: ReactNode
  children: ReactNode
  id?: string
  title: string
}) {
  return (
    <section className="scroll-mt-(--app-topbar) text-sm [&+section]:mt-9" id={id}>
      <div className="mb-3 flex min-h-9 flex-wrap items-center justify-between gap-2">
        <h2 className="min-w-0 text-lg font-semibold tracking-tight sm:text-xl">{title}</h2>
        {action}
      </div>
      {children}
    </section>
  )
}

export const settingsRow = 'group -mx-2 grid min-h-11 w-[calc(100%+1rem)] cursor-pointer grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 gap-y-1 rounded-sm px-2 py-2.5 text-left text-sm hover:bg-muted/60 focus-visible:outline-2 focus-visible:outline-ring sm:grid-cols-[var(--settings-label)_minmax(0,1fr)_auto]'

export function SettingsLabel({ children, icon: Icon }: { children: ReactNode; icon: LucideIcon }) {
  return (
    <span className="flex min-w-0 items-center gap-2.5 font-medium">
      <Icon aria-hidden="true" className="size-4 shrink-0 text-muted-foreground" />
      <span className="min-w-0">{children}</span>
    </span>
  )
}

export const settingsAction = 'col-start-2 row-span-2 row-start-1 text-[13px] font-medium text-muted-foreground group-hover:text-foreground sm:col-start-3 sm:row-span-1'

export function RepositoryDetailsSection({ children, website }: { children: ReactNode; website: string | null }) {
  return (
    <details className="group/listing text-sm">
      <summary className={settingsRow}>
        <SettingsLabel icon={BookOpen}>Public listing</SettingsLabel>
        <span className="text-[13px] text-muted-foreground max-sm:pl-[26px]">{website ?? 'No website'}</span>
        <span className={settingsAction}>
          <span className="group-open/listing:hidden">Edit</span>
          <span className="hidden group-open/listing:inline">Close</span>
        </span>
      </summary>
      <div className="py-4">{children}</div>
    </details>
  )
}

export const REPOSITORY_DETAIL_FIELDS = {
  description: 'Description',
  website_url: 'Website or documentation',
} as const

export function CiSection({ children }: { children: ReactNode }) {
  return <SettingsSection id="ci" title="GitHub connection">{children}</SettingsSection>
}

export function DangerZoneSection({ onDelete }: { onDelete: () => void }) {
  return (
    <div className="mt-8 flex flex-wrap items-center justify-between gap-3 border-t border-border pt-5 text-sm">
      <p className="text-muted-foreground">Deletion permanently removes the repository and its Git data from Scope.</p>
      <Button onClick={onDelete} size="sm" type="button" variant="destructive">Delete repository</Button>
    </div>
  )
}

export function AccessSection({
  children,
  ownerHandle,
  ready,
}: {
  children?: ReactNode
  ownerHandle: string
  ready?: boolean
}) {
  return (
    <SettingsSection
      action={ready && (
        <Button asChild size="sm">
          <Link from="/$owner/$repo/settings" to="." resetScroll={false} search={{ section: 'invite' }}>
            <UserPlus aria-hidden="true" /> Invite member
          </Link>
        </Button>
      )}
      id="people"
      title="Members"
    >
      {ready === false && <p className="mb-3 text-muted-foreground">Invitations open after the first push.</p>}
      <div className="[--settings-label:min(42%,20rem)]">
        <div className="grid min-h-11 items-center gap-x-4 gap-y-1 py-2 sm:grid-cols-[var(--settings-label)_minmax(0,1fr)]">
          <span className="font-medium">@{ownerHandle}</span>
          <span className="text-muted-foreground">Owner · Every file</span>
        </div>
        {children}
      </div>
    </SettingsSection>
  )
}
