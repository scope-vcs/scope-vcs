import type { VisibilityPreview } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { VisibilityImpact } from '@/features/repo-detail/visibility-impact'
import { cn } from '@/lib/utils'
import { ChevronDown, FilePlus2, History, ListChecks, Scale, type LucideIcon } from 'lucide-react'
import type { ReactNode } from 'react'

function Fact({ action, children, icon: Icon, label, warn = false }: {
  action?: ReactNode
  children: ReactNode
  icon: LucideIcon
  label: string
  warn?: boolean
}) {
  return (
    <div className="relative">
      <details className="group">
        <summary className={cn('flex min-h-11 cursor-pointer list-none items-center gap-3 font-medium [&::-webkit-details-marker]:hidden', warn && 'text-warning-strong', action && 'pr-28')}>
          <Icon aria-hidden className="size-4 shrink-0" />
          <span className="min-w-0">{label}</span>
          <ChevronDown aria-hidden className={cn('size-4 shrink-0 text-muted-foreground transition-transform group-open:rotate-180', !action && 'ml-auto')} />
        </summary>
        <div className="pb-3 text-pretty">{children}</div>
      </details>
      {action && <div className="absolute top-0 right-0 flex h-11 items-center">{action}</div>}
    </div>
  )
}

export function ReviewFacts({ license, onShareLicense, preview }: {
  license: { name?: string; shared: boolean } | null
  onShareLicense?: () => void
  preview: VisibilityPreview
}) {
  return (
    <div className="divide-y border-y">
      {license && (
        <Fact icon={Scale} warn={!license.shared}
          label={license.name ? `${license.name} ${license.shared ? 'included' : 'excluded'}` : 'No top-level license'}
          action={!license.shared && onShareLicense && <Button aria-label={`Include ${license.name}`} size="sm" variant="secondary" type="button" onClick={onShareLicense}><FilePlus2 />Include</Button>}>
          Public access alone doesn’t grant reuse rights. Check that a license covers these files.
        </Fact>
      )}
      {preview.changes.length > 0 && (
        <Fact icon={History} label="History and downloaded copies">
          Earlier versions leave the old zone. People keep downloaded copies and may need to download the project again.
        </Fact>
      )}
      <Fact icon={ListChecks} label="All access changes"><VisibilityImpact request={preview} /></Fact>
    </div>
  )
}
