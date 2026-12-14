import { Badge, type BadgeVariant } from '@/components/ui/badge'
import { cn } from '@/lib/utils'
import type { ComponentProps, ReactNode } from 'react'

export function CiLedgerRow({
  action,
  children,
  label,
  value,
}: {
  action: ReactNode
  children?: ReactNode
  label: string
  value: ReactNode
}) {
  return (
    <div className="grid min-h-8 grid-cols-[minmax(0,1fr)_auto] items-center gap-x-3 gap-y-1 sm:grid-cols-[var(--settings-label,150px)_minmax(0,1fr)_auto]">
      <span className="col-start-1 row-start-1 font-medium leading-5">{label}</span>
      <div className="col-span-full row-start-2 flex min-w-0 flex-wrap items-center gap-1.5 leading-5 text-muted-foreground sm:col-span-1 sm:col-start-2 sm:row-start-1">
        {value}
      </div>
      <div className="col-start-2 row-start-1 flex items-center justify-end sm:col-start-3">{action}</div>
      {children}
    </div>
  )
}

export function CiLedgerNote({
  className,
  tone = 'muted',
  ...props
}: ComponentProps<'p'> & { tone?: 'muted' | 'danger' }) {
  return (
    <p
      className={cn(
        'col-span-full break-words text-xs sm:col-start-2 leading-5 [overflow-wrap:anywhere]',
        tone === 'danger' ? 'text-danger-strong' : 'text-muted-foreground',
        className,
      )}
      {...props}
    />
  )
}

export function CiStrip({ className, ...props }: ComponentProps<'div'>) {
  return (
    <div
      className={cn(
        'flex flex-wrap items-center justify-between gap-2.5 border-t border-border pt-3',
        className,
      )}
      {...props}
    />
  )
}

export function CiPill({ className, variant = 'neutral', ...props }: ComponentProps<'span'> & { variant?: BadgeVariant }) {
  return <Badge className={cn('rounded-full px-2 tabular-nums', className)} variant={variant} {...props} />
}
