import type { RepoParams } from '@/api/types'
import type { RepoSummaryResponse, RepositoryActor } from '@/api/types.generated'
import { ApplicationTopbar, type TopbarItem } from '@/components/application-topbar'
import { AppShell } from '@/components/app-shell'
import { BlockSkeleton } from '@/components/ui/skeleton'
import { repoResourceScope } from '@/features/repo-detail/repo-resource-scope'
import { RepositorySearch } from '@/features/repo-search/repository-search'
import { RepositorySearchProvider } from '@/features/repo-search/repository-search-context'
import { useAuth } from '@clerk/tanstack-react-start'
import { Link, useLocation, useParams, useRouter, useSearch } from '@tanstack/react-router'
import { type ReactNode, useState } from 'react'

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
  const requestLocation = useRequestReturnLocation(
    isLoaded && repo ? repoResourceScope(repo, userId ?? null) : null,
    router.buildLocation({ params, to: '/$owner/$repo/requests' }).pathname,
  )
  const pathname = useLocation({ select: (location) => location.pathname })
  const view = useSearch({ strict: false, select: (search) => search.view })
  const runId = useParams({ strict: false, select: (params) => params.runId })
  const workflow = useSearch({ strict: false, select: (search) => search.workflow })
  const sections = repo
    ? repoSectionsForActor(repo.access.actor)
    : pendingRepoSections(Boolean(userId))
  const openRequestCount = repo?.open_request_count ?? 0
  const active = activeRepoSection((to) => {
    const target = router.buildLocation({ params, to }).pathname
    return pathname === target || pathname.startsWith(`${target}/`)
  })
  const returnToRequest = active === 'requests' ? null : requestLocation
  const items = sections.map<TopbarItem>((section) => {
    const target = section.key === 'requests' ? returnToRequest : null
    const returnToRun = section.key === 'runs' && runId
    return {
      active: active === section.key,
      label: section.label,
      node: (
        <>
          <Link
            activeOptions={{ exact: section.key === 'home' }}
            aria-current={active === section.key ? 'page' : undefined}
            aria-describedby={section.key === 'requests' && openRequestCount > 0 ? 'repo-open-requests' : undefined}
            className="relative -mx-1 flex h-full items-center px-1 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring"
            params={params}
            to={target?.pathname ?? section.to}
            search={target?.search ?? (returnToRun ? { view, workflow } : { view })}
            hash={returnToRun ? `run-${runId}` : target?.hash}
            hashScrollIntoView={!returnToRun}
          >
            {section.label}
            {section.key === 'requests' && openRequestCount > 0 && (
              <span
                aria-hidden="true"
                className="absolute -right-1 top-0.5 z-10 flex h-3.5 min-w-3.5 items-center justify-center rounded-full bg-accent px-[3px] text-[10px] leading-none tabular-nums text-muted-foreground ring-2 ring-background min-[896px]:-right-2 min-[896px]:top-1.5"
              >
                {openRequestCount}
              </span>
            )}
          </Link>
          {section.key === 'requests' && openRequestCount > 0 && (
            <span hidden id="repo-open-requests">{openRequestCount} open requests</span>
          )}
        </>
      ),
    }
  })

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
          search={repo ? <RepositorySearch params={params} repo={repo} /> : <BlockSkeleton className="h-8 w-full" />}
        />
      }
    >
      {children}
    </AppShell>
    </RepositorySearchProvider>
  )
}

type RepoSection = (typeof REPO_SECTIONS)[number]['key']

const REPO_SECTIONS = [
  { key: 'home', label: 'Home', to: '/$owner/$repo' },
  { key: 'code', label: 'Code', to: '/$owner/$repo/code' },
  { key: 'requests', label: 'Requests', to: '/$owner/$repo/requests' },
  { key: 'runs', label: 'Runs', to: '/$owner/$repo/runs' },
  { key: 'settings', label: 'Settings', to: '/$owner/$repo/settings' },
] as const

type RepoRoute = (typeof REPO_SECTIONS)[number]['to']

function repoSectionsForActor(actor: RepositoryActor) {
  return actor === 'Public'
    ? REPO_SECTIONS.filter(({ key }) => key !== 'runs' && key !== 'settings')
    : REPO_SECTIONS
}

function pendingRepoSections(signedIn: boolean) {
  return signedIn ? REPO_SECTIONS : repoSectionsForActor('Public')
}

function activeRepoSection(
  matches: (route: RepoRoute) => boolean,
): RepoSection {
  if (matches('/$owner/$repo/settings')) return 'settings'
  if (matches('/$owner/$repo/runs')) return 'runs'
  if (matches('/$owner/$repo/requests')) return 'requests'
  if (matches('/$owner/$repo/code')) return 'code'
  return 'home'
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
