import { loadCliInstallStateForRequest } from '@/api/cli-install'
import { loadAuthenticatedAccountForRequest } from '@/api/profile'
import { ApplicationPendingShell } from '@/components/application-pending-shell'
import { RouteErrorPage } from '@/components/route-error-page'
import { MarketingLandingPage } from '@/features/marketing/marketing-landing-page'
import { createFileRoute, redirect } from '@tanstack/react-router'
import { createServerFn } from '@tanstack/react-start'

const loadIndex = createServerFn({ method: 'GET' }).handler(async () => {
  const { auth } = await import('@clerk/tanstack-react-start/server')
  const { isAuthenticated } = await auth()

  if (!isAuthenticated) {
    return loadCliInstallStateForRequest()
  }

  const account = await loadAuthenticatedAccountForRequest()
  const handle = account.user?.handle
  if (handle) redirect({ params: { owner: handle }, throw: true, to: '/$owner' })
  throw new Error('Signed-in account is missing a Scope handle.')
})

export const Route = createFileRoute('/')({
  loader: () => loadIndex(),
  errorComponent: ({ error }) => (
    <RouteErrorPage error={error} fallbackMessage="Unexpected page error" title="Scope unavailable" />
  ),
  pendingComponent: IndexPending,
  component: IndexRoute,
})

function IndexPending() {
  return <ApplicationPendingShell label="Loading Scope" />
}

function IndexRoute() {
  const state = Route.useLoaderData()
  return (
    <MarketingLandingPage
      cliInstallCommands={state.cliInstallCommands}
      initialCliPlatform={state.initialCliPlatform}
    />
  )
}
