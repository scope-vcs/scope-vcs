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
