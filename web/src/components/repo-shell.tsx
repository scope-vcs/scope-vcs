import type { RepoParams } from '@/api/types'
import type { RepoSummaryResponse } from '@/api/types.generated'
import { ApplicationTopbar, type TopbarItem } from '@/components/application-topbar'
import { AppShell } from '@/components/app-shell'
import { Button } from '@/components/ui/button'
import { repoResourceScope } from '@/features/repo-detail/repo-resource-scope'
import { RepositoryTools } from '@/features/repo-detail/repository-tools'
import { RepositorySearch, RepositorySearchPlaceholder } from '@/features/repo-search/repository-search'
import { RepositorySearchProvider } from '@/features/repo-search/repository-search-context'
import { useAuth } from '@clerk/tanstack-react-start'
import { Ellipsis } from 'lucide-react'
import { Link, useLocation, useRouter, useSearch } from '@tanstack/react-router'
import { type ReactNode, useState } from 'react'

const REPO_SECTIONS = [
  { label: 'Home', to: '/$owner/$repo' },
  { label: 'Requests', to: '/$owner/$repo/requests' },
  { label: 'Settings', to: '/$owner/$repo/settings' },
] as const

export function RepoShell({
  children,
  params,
  repo,
}: {
  children: ReactNode
  params: RepoParams
  repo: RepoSummaryResponse | null
}) {
  const router = useRouter()
  const { isLoaded, userId } = useAuth()
  const pathname = useLocation({ select: (location) => location.pathname })
  const view = useSearch({ strict: false, select: (search) => search.view })
  const requestLocation = useRequestReturnLocation(
    isLoaded && repo ? repoResourceScope(repo, userId ?? null) : null,
    router.buildLocation({ params, to: '/$owner/$repo/requests' }).pathname,
  )
  const items: TopbarItem[] = []
  for (const section of REPO_SECTIONS) {
    if (section.to === '/$owner/$repo/settings' && (!repo || repo.access.actor === 'Public')) continue
    const path = router.buildLocation({ params, to: section.to }).pathname
    const home = section.to === '/$owner/$repo'
    const active = pathname === path || pathname === `${path}/` || (!home && pathname.startsWith(`${path}/`))
    const target = !active && section.to === '/$owner/$repo/requests' && requestLocation?.search.view === view
      ? requestLocation
      : null
    items.push({
      active,
      label: section.label,
      node: (
        <Link
          activeOptions={{ exact: home }}
          aria-current={active ? 'page' : undefined}
          className="-mx-1 flex h-full items-center px-1 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring"
          params={params}
          to={target?.pathname ?? section.to}
          search={target?.search ?? { view }}
          hash={target?.hash}
        >
          {section.label}
        </Link>
      ),
    })
  }

  return (
    <RepositorySearchProvider>
      <AppShell
        header={
          <ApplicationTopbar
            facts={!repo || repo.lifecycle_state === 'Ready'
              ? []
              : [{
                  id: 'lifecycle',
                  label: 'Awaiting first push',
                  semantic: 'warning' as const,
                }]}
            items={items}
            repository={params}
            search={repo ? <RepositorySearch params={params} repo={repo} /> : <RepositorySearchPlaceholder />}
            tools={repo ? <RepositoryTools params={params} /> : (
              <Button aria-label="Repository tools" disabled size="icon-sm" type="button" variant="ghost"><Ellipsis /></Button>
            )}
          />
        }
      >
        {children}
      </AppShell>
    </RepositorySearchProvider>
  )
}

function useRequestReturnLocation(scope: string | null, requestsPath: string) {
  const location = useLocation()
  const [remembered, setRemembered] = useState<{
    scope: string | null
    location: typeof location | null
  }>({ scope: null, location: null })
  const inRequests = location.pathname === requestsPath || location.pathname.startsWith(`${requestsPath}/`)
  const selected = scope && inRequests && location.pathname !== requestsPath && location.pathname !== `${requestsPath}/`
    ? location
    : null

  if (remembered.scope !== scope || (inRequests && remembered.location !== selected)) {
    const next = { scope, location: selected }
    setRemembered(next)
    return next.location
  }
  return remembered.location
}
