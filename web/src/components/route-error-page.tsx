import { PageErrorAlert } from '@/components/page-error-alert'
import { PageRail } from '@/components/page-header'
import { AppShell } from '@/components/app-shell'
import { ApplicationTopbar } from '@/components/application-topbar'
import { RecoveryActions } from '@/components/route-not-found-page'
import { useEffect } from 'react'
import { reportFrontendError } from '@/analytics/diagnostics'

export function RouteErrorPage({
  error,
  fallbackMessage,
  title,
}: RouteErrorProps) {
  return (
    <AppShell header={<ApplicationTopbar />}>
      <RouteErrorContent
        error={error}
        fallbackMessage={fallbackMessage}
        title={title}
      />
    </AppShell>
  )
}

export function RouteErrorContent({
  error,
  fallbackMessage,
  title,
}: RouteErrorProps) {
  const message = error instanceof Error ? error.message : fallbackMessage

  useEffect(() => {
    reportFrontendError(error, 'route')
  }, [error])

  return (
    <PageRail className="py-14">
      <div className="mx-auto max-w-[490px] [overflow-wrap:anywhere]">
        <PageErrorAlert className="mt-0" title={title}>
          {message}
        </PageErrorAlert>
        <RecoveryActions retry />
      </div>
    </PageRail>
  )
}

type RouteErrorProps = {
  error: unknown
  fallbackMessage: string
  title: string
}
