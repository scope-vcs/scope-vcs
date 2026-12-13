import { cn } from '@/lib/utils'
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

const EMPTY_ITEMS: TopbarItem[] = []
const EMPTY_FACTS: TopbarFact[] = []

export function ApplicationTopbar({
  contextLabel,
  facts = EMPTY_FACTS,
  items = EMPTY_ITEMS,
  repository,
  search,
}: {
  contextLabel?: string
  facts?: TopbarFact[]
  items?: TopbarItem[]
  repository?: { owner: string; repo: string }
  search?: ReactNode
}) {
  return (
    <header className="application-topbar sticky top-0 z-40 border-b border-border bg-card">
      <PageRail className="flex min-h-14 flex-wrap items-center gap-x-3 md:flex-nowrap md:gap-x-4 lg:gap-x-6">
        <Link
          aria-label="Scope home"
          className="flex size-6 shrink-0 items-center justify-center rounded-md text-foreground focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
          to="/"
        >
          <ScopeMark />
        </Link>

        {repository ? (
          <RepositoryIdentity
            compact={Boolean(search)}
            facts={facts}
            owner={repository.owner}
            repo={repository.repo}
          />
        ) : contextLabel ? (
          <span className="min-w-0 truncate text-sm text-muted-foreground">
            {contextLabel}
          </span>
        ) : null}

        {search && (
          <div className="order-5 mb-2 min-w-0 basis-full md:order-none md:mb-0 md:max-w-[32rem] md:flex-1 md:basis-0">
            {search}
          </div>
        )}

        {items.length > 0 && (
          <nav
            aria-label="Primary"
            className="scrollbar-none order-last -mx-(--app-inset) flex h-11 w-[calc(100%+2*var(--app-inset))] items-center gap-4 overflow-x-auto border-t border-border px-(--app-inset) text-[13px] font-medium md:order-none md:mx-0 md:ml-auto md:h-auto md:w-auto md:gap-1 md:overflow-visible md:border-t-0 md:px-0"
          >
            {items.map((item) => (
              <div
                className={cn(
                  'relative flex h-full shrink-0 items-center transition-colors after:absolute after:inset-x-0 after:bottom-0 after:h-0.5 after:rounded-full md:h-8 md:rounded-md md:after:hidden',
                  item.active
                    ? 'text-foreground after:bg-foreground md:bg-accent'
                    : 'text-muted-foreground after:bg-transparent hover:text-foreground md:hover:bg-accent/60',
                )}
                key={item.label}
              >
                {item.node}
              </div>
            ))}
          </nav>
        )}

        <div className={cn('ml-auto flex shrink-0 items-center', items.length > 0 && 'min-h-12 md:ml-0')}>
          <AccountControl />
        </div>
      </PageRail>
    </header>
  )
}

function RepositoryIdentity({
  compact,
  facts,
  owner,
  repo,
}: {
  compact: boolean
  facts: TopbarFact[]
  owner: string
  repo: string
}) {
  return (
    <div className={cn('flex min-w-0 flex-1 items-center gap-2 text-sm', compact && 'md:flex-none md:max-w-[27%]')}>
      <div className="flex min-w-0 items-center gap-1.5">
        <Link
          className="max-w-[90px] truncate text-[13px] text-muted-foreground transition-colors hover:text-foreground focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring sm:max-w-[130px]"
          params={{ owner }}
          title={owner}
          to="/$owner"
        >
          {owner}
        </Link>
        <span aria-hidden className="text-muted-foreground/50">
          /
        </span>
        <Link
          className="min-w-0 truncate text-[13px] font-semibold tracking-[-0.01em] text-foreground focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
          params={{ owner, repo }}
          title={`${owner}/${repo}`}
          to="/$owner/$repo"
        >
          {repo}
        </Link>
      </div>
      {facts.length > 0 && (
        <div className="flex min-w-0 items-center gap-2">
          {facts.map((fact) => (
            <span
              className="flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground"
              key={fact.id}
            >
              {fact.semantic && (
                <span
                  aria-hidden
                  className="size-2 rounded-full"
                  style={{ background: `var(--${fact.semantic})` }}
                />
              )}
              <span className="truncate">{fact.label}</span>
            </span>
          ))}
        </div>
      )}
    </div>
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
    <div className="flex size-7 items-center justify-center">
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
