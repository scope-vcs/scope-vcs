import { deleteAccountForRequest } from '@/api/account'
import {
  createCliExchangeGrantForRequest,
  listCliSessionsForRequest,
  revokeCliSessionForRequest,
  parseRevokeCliSessionInput,
} from '@/api/cli-login'
import { ApplicationTopbar } from '@/components/application-topbar'
import { AppShell } from '@/components/app-shell'
import { CopyableCodeBlock } from '@/components/copyable-code-block'
import { PageContent } from '@/components/page-header'
import { RouteErrorPage } from '@/components/route-error-page'
import { PageErrorAlert } from '@/components/page-error-alert'
import { Button } from '@/components/ui/button'
import { TerminalPermissions } from '@/features/account/terminal-permissions'
import { ThemeSection } from '@/features/account/theme-section'
import { CliAccessSection, SettingsLayout } from '@/features/account/settings-sections'
import { SettingsPagePending } from '@/features/account/settings-page-pending'
import { CliSessionList } from '@/features/account/cli-session-list'
import {
  loadCliSessionsHandoff,
  retainRevokedCliSession,
  useCliSessionsResource,
} from '@/features/account/cli-sessions-resource'
import { DeleteAccountSection } from '@/features/account/delete-account-section'
import { useAuth } from '@clerk/tanstack-react-start'
import { AbsoluteTimestamp } from '@/components/timestamp'
import { createFileRoute, redirect } from '@tanstack/react-router'
import { createServerFn } from '@tanstack/react-start'
import { LoaderCircle, Plus } from 'lucide-react'
import { useState } from 'react'
import { toast } from 'sonner'
import type { CliExchangeGrantResponse } from '@/api/types.generated'
import { usePendingActions } from '@/lib/use-pending-actions'

const hasSettingsAuth = createServerFn({ method: 'GET' }).handler(async () => {
  const { auth } = await import('@clerk/tanstack-react-start/server')
  return (await auth()).isAuthenticated
})

const loadCliSessions = createServerFn({ method: 'GET' }).handler(async () => {
  const { auth } = await import('@clerk/tanstack-react-start/server')
  const [{ userId }, sessions] = await Promise.all([auth(), listCliSessionsForRequest()])
  return { viewerId: userId, sessions }
})

const loadSessionsForResource = async () => (await loadCliSessions()).sessions

const createCliExchangeGrant = createServerFn({ method: 'POST' }).handler(
  createCliExchangeGrantForRequest,
)

const deleteAccount = createServerFn({ method: 'POST' }).handler(deleteAccountForRequest)

const revokeCliSession = createServerFn({ method: 'POST' })
  .validator(parseRevokeCliSessionInput)
  .handler(({ data }) => revokeCliSessionForRequest(data))

export const Route = createFileRoute('/settings')({
  beforeLoad: async ({ location }) => {
    if (!await hasSettingsAuth()) {
      redirect({ params: { _splat: '' }, search: { redirect_url: location.href }, throw: true, to: '/sign-in/$' })
    }
  },
  loader: () => loadCliSessionsHandoff(loadCliSessions),
  errorComponent: ({ error }) => (
    <RouteErrorPage error={error} fallbackMessage="Could not load terminal sessions." title="Account settings unavailable" />
  ),
  pendingComponent: SettingsPagePending,
  component: SettingsRoute,
})

function SettingsRoute() {
  const { userId } = useAuth()
  if (!userId) return <SettingsPagePending />
  return <AccountSettings key={userId} userId={userId} />
}

function AccountSettings({ userId }: { userId: string }) {
  const loaded = Route.useLoaderData()
  const { sessions, resource } = useCliSessionsResource({
    viewerId: userId,
    handoff: loaded,
    load: loadSessionsForResource,
  })
  const [grant, setGrant] = useState<CliExchangeGrantResponse | null>(null)
  const { pending, run } = usePendingActions()
  const [error, setError] = useState<string | null>(null)

  async function createGrant() {
    await run('grant', async () => {
      setError(null)
      try {
        setGrant(await createCliExchangeGrant())
        toast.success('Login command created')
      } catch (error) {
        setError(error instanceof Error ? error.message : 'Could not create login command')
      }
    })
  }

  async function revokeSession(sessionId: string) {
    await run(sessionId, async () => {
      setError(null)
      try {
        await revokeCliSession({ data: { sessionId } })
        retainRevokedCliSession(userId, sessionId)
        toast.success('CLI session revoked')
      } catch (error) {
        setError(error instanceof Error ? error.message : 'Could not revoke CLI session')
      }
    })
  }

  return (
    <AppShell header={<ApplicationTopbar contextLabel="Settings" />}>
      <PageContent>
        <SettingsLayout>
          <CliAccessSection
            action={(
              <Button
                disabled={pending.has('grant') || Boolean(grant)}
                onClick={() => void createGrant()}
                size="sm"
                type="button"
                variant="secondary"
              >
                {pending.has('grant') ? <LoaderCircle className="animate-spin" /> : <Plus />}
                <span>New login command</span>
              </Button>
            )}
          >
            {error && (
              <PageErrorAlert className="mt-0 mb-4" title="CLI session update failed">
                {error}
              </PageErrorAlert>
            )}
            {grant && (
              <div className="mb-4 space-y-2">
                <TerminalPermissions />
                <p className="text-sm font-medium">Keep this command private. Anyone who runs it first gets access.</p>
                <CopyableCodeBlock value={`scope login --exchange ${grant.exchange_token}`} />
                <p className="text-xs leading-4 text-muted-foreground">
                  <AbsoluteTimestamp prefix="Expires " value={grant.expires_at_unix} />.{' '}
                  <button className="underline" onClick={() => setGrant(null)} type="button">Hide command</button>
                </p>
              </div>
            )}
            {resource.error && (
              <PageErrorAlert title="Could not refresh terminal sessions">
                {resource.error} <button className="underline" onClick={resource.retry} type="button">Try again</button>
              </PageErrorAlert>
            )}
            {resource.status === 'loading' ? (
              <p className="text-sm text-muted-foreground" role="status">Loading terminal sessions…</p>
            ) : (!resource.error || sessions.length > 0) && (
              <CliSessionList
                pending={pending}
                revokeSession={(sessionId) => void revokeSession(sessionId)}
                sessions={sessions}
              />
            )}
          </CliAccessSection>
          <ThemeSection />
          <DeleteAccountSection deleteAccount={() => deleteAccount()} />
        </SettingsLayout>
      </PageContent>
    </AppShell>
  )
}
