import { cn } from '@/lib/utils'
import type { ReactNode, RefCallback } from 'react'
import { enterRef } from './entrance'

type RailElement = 'div' | 'main' | 'section'
type RailProps = {
  as?: RailElement
  children: ReactNode
  className?: string
  ref?: RefCallback<HTMLElement>
}

function AppRail({
  as: Component = 'div',
  children,
  className,
  ref,
}: RailProps) {
  return (
    <Component className={cn('app-rail mx-auto w-full max-w-(--app-rail)', className)} ref={ref}>
      {children}
    </Component>
  )
}

export function PageRail({
  as,
  children,
  className,
  ref,
}: RailProps) {
  return (
    <AppRail as={as} className={cn('px-(--app-inset)', className)} ref={ref}>
      {children}
    </AppRail>
  )
}

export function PageContent({
  children,
  className,
}: {
  children: ReactNode
  className?: string
}) {
  return (
    <PageRail
      as="section"
      className={cn('scope-content-enter py-8 lg:py-10', className)}
      ref={enterRef}
    >
      {children}
    </PageRail>
  )
}

export function WorkbenchPane({
  children,
  className,
}: {
  children: ReactNode
  className?: string
}) {
  return (
    <AppRail className={cn('scope-content-enter', className)} ref={enterRef}>
      {children}
    </AppRail>
  )
}

export function PageHeader({
  description,
  title,
}: {
  description?: ReactNode
  title: ReactNode
}) {
  return (
    <header className="flex flex-col gap-5 sm:flex-row sm:items-start sm:justify-between">
      <div className="min-w-0">
        <h1 className="page-title">
          {title}
        </h1>
        {description && (
          <p className="mt-2 max-w-[62ch] text-[15px] leading-6 text-muted-foreground">
            {description}
          </p>
        )}
      </div>
    </header>
  )
}

export function WorkbenchBar({
  actions,
  className,
  summary,
  title,
  titleHidden = false,
  page = false,
}: {
  actions?: ReactNode
  className?: string
  summary?: ReactNode
  title: ReactNode
  titleHidden?: boolean
  page?: boolean
}) {
  return (
    <div
      className={cn(
        'flex flex-wrap items-center justify-between gap-x-4 gap-y-2 px-(--app-inset)',
        page ? 'pt-8 pb-5 max-sm:flex-col max-sm:items-start lg:pt-10' : 'min-h-14 py-3',
        className,
      )}
    >
      <h1 className={summary || titleHidden ? 'sr-only' : page ? 'page-title' : 'text-sm font-semibold'}>{title}</h1>
      {summary && <div className="min-w-0 flex-[1_1_auto] text-sm text-muted-foreground">{summary}</div>}
      {actions && (
        <div className={cn('ml-auto flex min-w-0 flex-wrap items-center justify-end gap-2', page && 'max-sm:ml-0 max-sm:max-w-full max-sm:justify-start')}>
          {actions}
        </div>
      )}
    </div>
  )
}

export function WorkbenchBody({ children }: { children: ReactNode }) {
  return (
    <div className="min-w-0 border-t border-border px-(--app-inset) pb-14">
      {children}
    </div>
  )
}
