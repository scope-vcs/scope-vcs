import { PageErrorAlert } from '@/components/page-error-alert'
import { PageRail } from '@/components/page-header'
import { AppShell } from '@/components/app-shell'
import { ApplicationTopbar } from '@/components/application-topbar'
import { RecoveryActions } from '@/components/route-not-found-page'
import { OFFLINE_PAGE_MESSAGE } from '@/lib/missing-assets'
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
  inline = false,
  title,
}: RouteErrorProps & { inline?: boolean }) {
  const message = error instanceof Error ? error.message : fallbackMessage

  useEffect(() => {
    reportFrontendError(error, 'route')
  }, [error])

  const offline = message === OFFLINE_PAGE_MESSAGE
  useEffect(() => {
    if (!offline) return
    const reload = () => window.location.reload()
    if (navigator.onLine) return reload()
    window.addEventListener('online', reload)
    return () => window.removeEventListener('online', reload)
  }, [offline])

  const content = (
    <div className="max-w-[490px] [overflow-wrap:anywhere]">
      <PageErrorAlert className="mt-0" title={title}>
        {message}
      </PageErrorAlert>
      <RecoveryActions retry />
    </div>
  )
  return inline ? content : <PageRail className="py-14">{content}</PageRail>
}

type RouteErrorProps = {
  error: unknown
  fallbackMessage: string
  title: string
}
