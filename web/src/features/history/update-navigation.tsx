import type { RepoParams } from '@/api/types'
import { Button } from '@/components/ui/button'
import { useRepositorySearch } from '@/features/repo-search/repository-search-context'
import { cn } from '@/lib/utils'
import { Link } from '@tanstack/react-router'
import { ChevronLeft, ChevronRight, History } from 'lucide-react'
import type { ReactNode } from 'react'

export function UpdateNavigation({
  snapshot,
  newer,
  older,
  params,
  viewingAs,
}: {
  snapshot?: { update: string; file?: string }
  newer: string | null
  older: string | null
  params: RepoParams
  viewingAs?: ReactNode
}) {
  const search = useRepositorySearch()
  return (
    <nav aria-label="Update navigation" className="flex flex-wrap items-center gap-x-4 gap-y-1 py-3 text-[13px] max-sm:grid max-sm:grid-cols-[auto_minmax(0,1fr)]">
      <button
        className="flex min-h-8 items-center gap-1.5 rounded font-medium text-muted-foreground hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
        onClick={() => search.open('updates')}
        type="button"
      >
        <History aria-hidden className="size-4" /> Updates
      </button>
      <div className="flex items-center gap-2 max-sm:row-start-2">
        <NeighborLink entryId={older} params={params}>
          <ChevronLeft aria-hidden className="size-3.5" /> Older
        </NeighborLink>
        <NeighborLink entryId={newer} params={params}>
          Newer <ChevronRight aria-hidden className="size-3.5" />
        </NeighborLink>
      </div>
      <div className="ml-auto flex min-w-0 items-center max-sm:col-start-2 max-sm:row-start-1 [&>button]:min-w-0 [&>button]:shrink max-sm:[&>button>svg:first-child]:hidden">
        {viewingAs}
      </div>
      {snapshot && (
        <Button asChild className="justify-self-end max-sm:px-2 max-sm:text-xs" size="sm" variant="secondary">
          <Link params={params} search={snapshot} to="/$owner/$repo/code">
            <span>Browse <span className="max-sm:sr-only">this </span>version</span>
          </Link>
        </Button>
      )}
    </nav>
  )
}

function NeighborLink({
  children,
  entryId,
  params,
}: {
  children: ReactNode
  entryId: string | null
  params: RepoParams
}) {
  const className = 'flex min-h-8 items-center gap-0.5 rounded text-xs pointer-coarse:min-h-11'
  if (!entryId) {
    return <span aria-disabled="true" className={cn(className, 'text-muted-foreground/60')}>{children}</span>
  }
  return (
    <Link
      className={cn(className, 'hover:underline focus-visible:outline-2 focus-visible:outline-ring')}
      params={{ ...params, entryId }}
      to="/$owner/$repo/updates/$entryId"
    >
      {children}
    </Link>
  )
}
