import './application-topbar.css'
import { Link, useLocation } from '@tanstack/react-router'
import type { ReactNode } from 'react'
import { ScopeMark } from '@/components/scope-logo'
import { PageRail } from '@/components/page-header'
import { Button } from '@/components/ui/button'
import { UserButton, useAuth } from '@clerk/tanstack-react-start'
import { Settings } from 'lucide-react'

export type TopbarItem = {
  active?: boolean
  label: string
  node: ReactNode
}

type TopbarFact = {
  id: string
  label: ReactNode
  semantic?: 'warning'
}

const EMPTY_ITEMS: readonly TopbarItem[] = []
const EMPTY_FACTS: readonly TopbarFact[] = []

export function ApplicationTopbar({
  contextLabel,
  facts = EMPTY_FACTS,
  items = EMPTY_ITEMS,
  repository,
  search,
  tools,
}: {
  contextLabel?: string
  facts?: readonly TopbarFact[]
  items?: readonly TopbarItem[]
  repository?: { owner: string; repo: string }
  search?: ReactNode
  tools?: ReactNode
}) {
  return (
    <header className="application-topbar z-40 shrink-0 border-b bg-background">
      <PageRail className={repository ? 'repository-bar' : 'flex h-14 items-center gap-3'}>
        <div className="flex min-w-0 items-center gap-2 min-[896px]:gap-3.5">
          <Link aria-label="Scope home" className="-ml-0.5 flex h-11 w-6 shrink-0 items-center" to="/">
            <ScopeMark className="size-6" />
          </Link>
          {repository ? (
            <div className="flex min-w-0 flex-1 items-center gap-1.5 text-sm">
              <Link className="shrink-0 max-w-[45%] truncate text-muted-foreground hover:text-foreground" params={{ owner: repository.owner }} title={repository.owner} to="/$owner">
                {repository.owner}
              </Link>
              <span aria-hidden className="text-border-strong">/</span>
              <Link className="min-w-0 truncate font-semibold tracking-tight" params={repository} title={repository.repo} to="/$owner/$repo">
                {repository.repo}
              </Link>
              {facts.map((fact) => (
                <span className="flex shrink-0 items-center gap-1.5 text-xs text-muted-foreground" key={fact.id}>
                  {fact.semantic && <span aria-hidden className="size-2 rounded-full" style={{ background: `var(--${fact.semantic})` }} />}
                  <span className="max-xl:sr-only">{fact.label}</span>
                </span>
              ))}
            </div>
          ) : contextLabel && (
            <span className="min-w-0 truncate text-sm font-medium">{contextLabel}</span>
          )}
        </div>
        {items.length > 0 && (
          <nav aria-label="Primary">
            {items.map((item) => (
              <div data-active={item.active} key={item.label}>{item.node}</div>
            ))}
          </nav>
        )}
        <div className="ml-auto flex min-w-0 items-center justify-end gap-3.5">
          {search && <div className="repository-search">{search}</div>}
          {tools}
          <AccountControl />
        </div>
      </PageRail>
    </header>
  )
}

function AccountControl() {
  const { isLoaded, isSignedIn } = useAuth()
  const href = useLocation({ select: (location) => location.href })

  if (isLoaded && !isSignedIn) {
    return (
      <Button asChild size="sm" variant="secondary">
        <Link params={{ _splat: '' }} search={{ redirect_url: href }} to="/sign-in/$">
          Sign in
        </Link>
      </Button>
    )
  }
  return (
    <div className="flex size-7 shrink-0 items-center justify-center">
      {isLoaded && (
        <UserButton>
          <UserButton.MenuItems>
            <UserButton.Link
              href="/settings"
              label="Settings"
              labelIcon={<Settings className="size-4" />}
            />
          </UserButton.MenuItems>
        </UserButton>
      )}
    </div>
  )
}
