import { Button } from '@/components/ui/button'
import { History, Trash2 } from 'lucide-react'
import type { ReactNode } from 'react'

export function SettingsSection({
  action,
  children,
  description,
  id,
  title,
}: {
  action?: ReactNode
  children: ReactNode
  description?: string
  id?: string
  title: string
}) {
  return (
    <section className="mt-8 scroll-mt-20 text-sm" id={id}>
      <div className="mb-3 flex flex-wrap items-center justify-between gap-2 border-b border-border pb-2">
        <div className="min-w-0">
          <h2 className="text-[15px] font-semibold tracking-tight">{title}</h2>
          {description && <p className="mt-1 text-muted-foreground">{description}</p>}
        </div>
        {action}
      </div>
      {children}
    </section>
  )
}

export function RepositoryDetailsSection({ children }: { children: ReactNode }) {
  return (
    <SettingsSection description="These details are public." title="Repository details">
      {children}
    </SettingsSection>
  )
}

export function VisibilityChangesSection({
  children,
  onOpenHistory,
}: {
  children: ReactNode
  onOpenHistory?: () => void
}) {
  return (
    <SettingsSection
      action={(
        <Button disabled={!onOpenHistory} onClick={onOpenHistory} size="sm" type="button" variant="ghost">
          <History />
          View history
        </Button>
      )}
      title="File visibility changes"
    >
      {children}
    </SettingsSection>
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
    <details className="mt-8 border-t border-border pt-4 text-sm">
      <summary className="cursor-pointer font-medium text-danger-strong">Delete repository</summary>
      <div className="mt-3 flex flex-wrap items-center justify-between gap-3">
        <p className="text-muted-foreground">Permanently remove repository details and Git history from Scope.</p>
        <Button onClick={onDelete} size="sm" type="button" variant="destructive">
          <Trash2 />
          Delete repository
        </Button>
      </div>
    </details>
  )
}

export function AccessSection({ children, ownerHandle }: { children?: ReactNode; ownerHandle: string }) {
  return (
    <SettingsSection title="Members">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="font-medium">@{ownerHandle}</span>
        <span className="text-muted-foreground">Owner · Every file</span>
      </div>
      {children}
    </SettingsSection>
  )
}
