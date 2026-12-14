import type { RepoParams } from '@/api/types'
import { cn } from '@/lib/utils'
import { Link } from '@tanstack/react-router'
import { ArrowLeft, ChevronLeft, ChevronRight } from 'lucide-react'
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
  return (
    <nav aria-label="Update navigation" className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2 px-(--app-inset) py-2 text-xs max-sm:grid max-sm:grid-cols-[1fr_auto]">
      <Link
        className="flex items-center gap-1.5 rounded py-1 text-muted-foreground hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
        params={params}
        to="/$owner/$repo"
      >
        <ArrowLeft aria-hidden="true" className="size-3.5" /> Home
      </Link>
      <span className="ml-auto flex flex-wrap items-center justify-end gap-x-3 gap-y-2 max-sm:contents">
        {snapshot && (
          <Link className="rounded py-1 font-medium max-sm:row-start-2 hover:underline focus-visible:outline-2 focus-visible:outline-ring" params={params} search={snapshot} to="/$owner/$repo/code">
            Browse <span className="max-[360px]:sr-only">this </span>version
          </Link>
        )}
        <span className="flex justify-end empty:hidden">{viewingAs}</span>
        <span className="flex items-center justify-end gap-1 max-sm:col-start-2 max-sm:row-start-2">
          <NeighborLink entryId={older} params={params}>
            <ChevronLeft aria-hidden="true" className="size-3.5" /> Older
          </NeighborLink>
          <NeighborLink entryId={newer} params={params}>
            Newer <ChevronRight aria-hidden="true" className="size-3.5" />
          </NeighborLink>
        </span>
      </span>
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
  const className = 'flex items-center gap-1 rounded-md border border-border px-2.5 py-1'
  if (!entryId) {
    return <span aria-disabled="true" className={cn(className, 'text-muted-foreground/60')}>{children}</span>
  }
  return (
    <Link
      className={cn(className, 'hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring')}
      params={{ ...params, entryId }}
      to="/$owner/$repo/updates/$entryId"
    >
      {children}
    </Link>
  )
}
