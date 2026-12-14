import { Button } from '@/components/ui/button'
import type { ReactNode } from 'react'

export const detailsRowClass = 'grid min-h-8 grid-cols-[min(6.5rem,29%)_minmax(0,1fr)_auto] items-center gap-2'

export function DetailsRow({ action, children, label }: { action?: ReactNode; children: ReactNode; label: string }) {
  return (
    <div className={detailsRowClass}>
      <span className="text-muted-foreground">{label}</span>
      <span className="min-w-0 [overflow-wrap:anywhere]">{children}</span>
      {action ?? <span />}
    </div>
  )
}

export function DetailsToggle({ expanded, label, onToggle }: { expanded: boolean; label: string; onToggle: () => void }) {
  return (
    <Button aria-expanded={expanded} className="h-6 px-1.5 text-xs" onClick={onToggle} size="sm" type="button" variant="ghost">
      {expanded ? 'Hide' : label}
    </Button>
  )
}
