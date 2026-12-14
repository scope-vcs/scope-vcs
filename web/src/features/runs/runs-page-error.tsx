import { RouteErrorContent } from '@/components/route-error-page'
import { RunsLayout } from './run-layout'
import { PageErrorAlert } from '@/components/page-error-alert'
import { Button } from '@/components/ui/button'

export function RunsPageError({ error }: { error: unknown }) {
  return (
    <RunsLayout>
      <RouteErrorContent
        inline
        error={error}
        fallbackMessage="Unexpected runs error"
        title="Runs unavailable"
      />
    </RunsLayout>
  )
}

export function RunsRefreshAlert({ error, onRetry, title }: { error: string; onRetry: () => void; title: string }) {
  return (
    <div className="mb-5">
      <PageErrorAlert title={title}>
        <div className="flex flex-wrap items-center gap-3">
          <span>{error}</span>
          <Button onClick={onRetry} size="sm" variant="secondary">
            Retry now
          </Button>
        </div>
      </PageErrorAlert>
    </div>
  )
}
