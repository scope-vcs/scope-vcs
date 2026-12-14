import { PageContent } from '@/components/page-header'
import type { ReactNode } from 'react'

export function RunsLayout({ actions, children, failure }: {
  actions?: ReactNode
  children: ReactNode
  failure?: ReactNode
}) {
  return (
    <PageContent>
      <header className="mb-5 flex flex-wrap items-center gap-x-5 gap-y-3">
        <h1 className="page-title">Runs</h1>
        {failure}
        <div className="flex min-w-0 flex-wrap items-center gap-4 empty:hidden max-sm:basis-full sm:ml-auto">
          {actions}
        </div>
      </header>
      {children}
    </PageContent>
  )
}

export function RunsList({ children, pending }: { children: ReactNode; pending?: boolean }) {
  return (
    <div className="grid border-t border-border sm:grid-cols-[minmax(0,1fr)_minmax(0,1.55fr)_max-content_max-content] sm:gap-x-4 sm:border-0 lg:grid-cols-[minmax(0,1fr)_minmax(0,1.82fr)_fit-content(16%)_max-content_max-content] lg:gap-x-7">
      <div aria-hidden="true" className="col-span-full mb-1 hidden grid-cols-subgrid border-b border-border pb-2 text-xs text-muted-foreground sm:grid">
        <span>Workflow</span>
        <span>Commit and branch</span>
        <span className="max-lg:hidden">Event</span>
        <span className="text-right">Duration</span>
        <span className="text-right">When</span>
      </div>
      <ul aria-busy={pending} aria-label={pending ? 'Loading runs' : 'Workflow runs'} className="col-span-full grid grid-cols-subgrid">
        {children}
      </ul>
    </div>
  )
}

export const RUN_ROW_CLASS =
  'col-span-full grid min-h-11 grid-cols-[minmax(0,1fr)_auto] items-center gap-x-2 gap-y-1 py-3 text-xs text-muted-foreground sm:grid-cols-subgrid sm:gap-x-[inherit] sm:gap-y-0.5 sm:py-2 lg:text-[13px]'
export const RUN_REFERENCE_CLASS =
  'col-span-full col-start-1 row-start-2 flex min-w-0 flex-wrap items-baseline gap-x-2 pl-6 font-mono wrap-anywhere sm:col-span-1 sm:col-start-2 sm:row-start-1 sm:pl-0 sm:max-lg:row-span-2 sm:max-lg:flex-col sm:max-lg:gap-y-0.5 lg:flex-nowrap lg:gap-x-3'
export const RUN_EVENT_CLASS = 'min-w-0 pl-6 wrap-anywhere sm:max-lg:col-start-1 sm:max-lg:row-start-2 lg:pl-0'
export const RUN_DURATION_CLASS = 'col-start-2 row-start-1 text-right tabular-nums whitespace-nowrap sm:col-start-3 sm:max-lg:row-span-2 lg:col-start-4'
export const RUN_TIMESTAMP_CLASS = 'text-right tabular-nums whitespace-nowrap sm:max-lg:col-start-4 sm:max-lg:row-span-2'
export const RUN_LINK_CLASS = 'underline-offset-4 hover:text-foreground hover:underline'

export const RUN_PANE_CLASS =
  'flex flex-col px-(--app-inset) lg:h-[calc(100dvh-var(--app-topbar))] lg:min-h-96'

export const RUN_BODY_CLASS =
  'flex min-h-0 flex-1 flex-col gap-2 lg:grid lg:grid-cols-[16rem_minmax(0,1fr)] lg:gap-7 lg:grid-rows-[minmax(0,1fr)]'
