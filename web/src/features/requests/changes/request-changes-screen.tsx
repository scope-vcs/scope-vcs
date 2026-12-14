import type { RequestRevisionListResponse } from '@/api/types.generated'
import { Link } from '@tanstack/react-router'
import { ArrowLeft } from 'lucide-react'
import type { ReactNode } from 'react'
import { RequestRevisionStepper } from './request-revision-stepper'

export function RequestChangesScreen({
  children,
  params,
  revisions,
  selectedRevisionId,
  title,
}: {
  children: ReactNode
  params: { owner: string; repo: string; requestId: string }
  revisions: RequestRevisionListResponse | null
  selectedRevisionId: string | null
  title: ReactNode
}) {
  return (
    <div className="request-changes-screen @container w-full min-w-0 pb-10">
      <nav
        aria-label="Request changes navigation"
        className="flex flex-wrap items-center gap-x-1 gap-y-2 px-(--app-inset) pt-3 text-[13px] @[36rem]:gap-x-4 @[36rem]:pt-5"
      >
        <Link
          className="-ml-2 flex min-h-8 shrink-0 items-center gap-1.5 rounded-md px-2 text-muted-foreground hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring pointer-coarse:min-h-11"
          params={params}
          search={(current) => ({ view: current.view })}
          to="/$owner/$repo/requests/$requestId"
        >
          <ArrowLeft aria-hidden="true" className="size-3.5" /> <span className="max-[360px]:sr-only">Discussion</span>
        </Link>
        <h1 className="order-1 min-w-0 basis-full text-base font-semibold tracking-tight wrap-anywhere @[36rem]:order-none @[36rem]:flex-1">
          {title}
        </h1>
        {revisions ? (
          <RequestRevisionStepper
            key={selectedRevisionId}
            params={params}
            revisions={revisions}
            selectedRevisionId={selectedRevisionId}
          />
        ) : null}
      </nav>
      {children}
    </div>
  )
}
