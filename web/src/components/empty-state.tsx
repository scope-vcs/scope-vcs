import { Button } from '@/components/ui/button'
import { cn } from '@/lib/utils'
import type { ReactNode } from 'react'

export function EmptyState({
  action,
  className,
  description,
  icon,
  inline = false,
  title,
}: {
  action?: ReactNode
  className?: string
  description?: ReactNode
  icon?: ReactNode
  inline?: boolean
  title: ReactNode
}) {
  if (inline) {
    return (
      <p className={cn('text-sm leading-5 text-muted-foreground', className)}>
        {title}
      </p>
    )
  }

  return (
    <div
      className={cn(
        'flex flex-col items-center justify-center gap-4 px-4 py-12 text-center',
        className,
      )}
    >
      {icon && (
        <span className="text-muted-foreground [&_svg]:size-5">{icon}</span>
      )}
      <div>
        <p className="text-base font-semibold tracking-tight">{title}</p>
        {description && (
          <p className="mt-1 max-w-[46ch] text-sm leading-6 text-muted-foreground">
            {description}
          </p>
        )}
      </div>
      {action}
    </div>
  )
}

export function PanelState({
  busy,
  children,
  className,
  onRetry,
  role,
  tone = 'muted',
}: {
  busy?: boolean
  children: ReactNode
  className?: string
  onRetry?: () => void
  role?: 'alert'
  tone?: 'error' | 'muted'
}) {
  return (
    <div
      aria-busy={busy ? true : undefined}
      className={cn(
        'flex h-full min-h-[220px] flex-col items-center justify-center gap-3 px-6 py-10 text-center text-sm leading-5',
        tone === 'error' ? 'text-danger-strong' : 'text-muted-foreground',
        className,
      )}
      role={role}
    >
      {children}
      {onRetry && <Button onClick={onRetry} size="sm" type="button" variant="secondary">Retry</Button>}
    </div>
  )
}
