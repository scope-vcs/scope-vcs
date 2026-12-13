import { Link } from '@tanstack/react-router'
import { BookOpen, Trash2, UserPlus, type LucideIcon } from 'lucide-react'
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
    <section className="mt-8 scroll-mt-20 text-sm" id={id}>
      <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
        <h2 className="min-w-0 text-lg font-semibold tracking-tight sm:text-[22px]">{title}</h2>
        {action}
      </div>
      {children}
    </section>
  )
}

export const settingsRow = 'group -mx-2 grid min-h-[51px] w-[calc(100%+1rem)] cursor-pointer grid-cols-[minmax(0,1fr)_auto] items-center gap-x-3 gap-y-1 rounded-md px-2 py-3 text-left text-sm hover:bg-muted/50 focus-visible:outline-2 focus-visible:outline-ring sm:grid-cols-[32%_minmax(0,1fr)_auto] sm:py-2'

export function SettingsLabel({ children, icon: Icon }: { children: ReactNode; icon: LucideIcon }) {
  return (
    <span className="flex min-w-0 items-center gap-3 font-medium sm:text-[15px]">
      <span className="grid shrink-0 place-items-center text-success-strong sm:size-8 sm:rounded-lg sm:bg-success/10">
        <Icon aria-hidden="true" className="size-4" />
      </span>
      <span className="min-w-0">{children}</span>
    </span>
  )
}

export const settingsAction = 'col-start-2 row-span-2 row-start-1 text-[13px] font-medium group-hover:text-success-strong sm:col-start-3 sm:row-span-1'

export function RepositoryDetailsSection({ children, website }: { children: ReactNode; website: string | null }) {
  return (
    <details className="group/listing mt-8 text-sm">
      <summary className={settingsRow}>
        <SettingsLabel icon={BookOpen}>Public listing</SettingsLabel>
        <span className="text-muted-foreground">{website ?? 'No website'}</span>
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
    <button aria-label="Delete repository" className={settingsRow} onClick={onDelete} type="button">
      <SettingsLabel icon={Trash2}>Delete repository</SettingsLabel>
      <span className={settingsAction + ' text-danger-strong group-hover:text-danger-strong'}>Delete…</span>
    </button>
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
        <Link
          className="flex min-h-9 items-center gap-1.5 rounded-md bg-secondary px-3 font-medium hover:bg-muted"
          from="/$owner/$repo/settings"
          to="."
          resetScroll={false}
          search={{ section: 'invite' }}
        >
          <UserPlus className="size-4" /> Invite member
        </Link>
      )}
      id="people"
      title="Members"
    >
      {ready === false && <p className="mb-3 text-muted-foreground">Invitations open after the first push.</p>}
      <div className="grid min-h-8 items-center gap-x-3 gap-y-1 sm:grid-cols-[var(--settings-label)_minmax(0,1fr)]">
        <span className="font-medium">@{ownerHandle}</span>
        <span className="text-muted-foreground">Owner · Every file</span>
      </div>
      {children}
    </SettingsSection>
  )
}
