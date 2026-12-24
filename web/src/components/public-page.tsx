import { MAIN_CONTENT_ID } from '@/components/main-content'
import { PageRail } from '@/components/page-header'
import { ScopeLogo } from '@/components/scope-logo'
import { SiteLinks, ThemeSwitch } from '@/components/site-footer'
import { cn } from '@/lib/utils'
import { Link } from '@tanstack/react-router'
import type { ReactNode } from 'react'

export function PublicPage({ actions, children, footerLabel, headerClassName }: {
  actions: ReactNode
  children: ReactNode
  footerLabel?: string
  headerClassName?: string
}) {
  return (
    <PageRail className="flex min-h-dvh flex-col">
      <a className="fixed top-2 z-10 bg-foreground px-4 py-2 text-background not-focus:sr-only" href={`#${MAIN_CONTENT_ID}`}>
        Skip to content
      </a>
      <header className={cn('flex min-h-16 items-center justify-between gap-3 sm:min-h-20', headerClassName)}>
        <Link aria-label="Scope home" to="/">
          <ScopeLogo className="h-5 sm:h-6" />
        </Link>
        <div className="flex items-center gap-4 sm:gap-6">{actions}</div>
      </header>
      <main className="flex-1 outline-none" id={MAIN_CONTENT_ID} tabIndex={-1}>
        {children}
      </main>
      <footer className="flex flex-wrap items-center justify-between gap-4 border-t border-border py-5 text-[13px] text-muted-foreground">
        <SiteLinks className="flex flex-wrap gap-x-5 gap-y-3 [&_a:hover]:text-foreground" label={footerLabel} />
        <ThemeSwitch />
      </footer>
    </PageRail>
  )
}
