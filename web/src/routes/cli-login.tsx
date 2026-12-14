import {
  completeBrowserCliLoginForRequest,
  completeCliLoginForRequest,
  parseCompleteBrowserCliLoginInput,
  parseCompleteCliLoginInput,
} from '@/api/cli-login'
import { PageHeader } from '@/components/page-header'
import { AccessLayout } from '@/features/auth/access-layout'
import { PageErrorAlert } from '@/components/page-error-alert'
import { BlockSkeleton } from '@/components/ui/skeleton'
import { TerminalPermissions } from '@/features/account/terminal-permissions'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import {
  CLI_CALLBACK_FALLBACK_DELAY_MS,
  CLI_CALLBACK_HANDOFF_DELAY_MS,
  handOffCliCallbackToLocalCli,
  parseCliCallbackHandoffUrl,
} from '@/lib/cli-callback-handoff'
import { useUser } from '@clerk/tanstack-react-start'
import { createFileRoute, Link, useLocation } from '@tanstack/react-router'
import { createServerFn } from '@tanstack/react-start'
import { ArrowRight, KeyRound, LoaderCircle } from 'lucide-react'
import { useEffect, useState } from 'react'

const completeCliLogin = createServerFn({ method: 'POST' })
  .validator(parseCompleteCliLoginInput)
  .handler(({ data }) => completeCliLoginForRequest(data))

const completeBrowserCliLogin = createServerFn({ method: 'POST' })
  .validator(parseCompleteBrowserCliLoginInput)
  .handler(({ data }) => completeBrowserCliLoginForRequest(data))

type CliLoginSearch = {
  request_id?: string
}

export const Route = createFileRoute('/cli-login')({
  validateSearch: (search: Record<string, unknown>): CliLoginSearch => ({
    request_id:
      typeof search.request_id === 'string' &&
      search.request_id.startsWith('cli_browser_')
        ? search.request_id
        : undefined,
  }),
  component: CliLoginRoute,
})

function CliLoginRoute() {
  const { request_id: browserRequestId } = Route.useSearch()
  const { user } = useUser()
  return <TerminalLogin browserRequestId={browserRequestId} key={JSON.stringify([browserRequestId, user?.id])} />
}

function TerminalLogin({ browserRequestId }: { browserRequestId?: string }) {
  const { isLoaded, user } = useUser()
  const href = useLocation({ select: location => location.href })
  const [code, setCode] = useState('')
  const [state, setState] = useState<CliLoginRouteState>({ kind: 'idle' })
  const callbackUrl =
    state.kind === 'callback-handoff' ? state.callbackUrl : null

  useEffect(() => {
    if (!callbackUrl) {
      return
    }

    const handoff = window.setTimeout(() => {
      handOffCliCallbackToLocalCli(callbackUrl, window.location)
    }, CLI_CALLBACK_HANDOFF_DELAY_MS)
    const fallback = window.setTimeout(() => {
      setState((current) =>
        current.kind === 'callback-handoff' &&
        current.callbackUrl === callbackUrl
          ? { ...current, fallbackAvailable: true }
          : current,
      )
    }, CLI_CALLBACK_FALLBACK_DELAY_MS)

    return () => {
      window.clearTimeout(handoff)
      window.clearTimeout(fallback)
    }
  }, [callbackUrl])

  async function authorize() {
    if (!user || state.kind === 'pending' || (!browserRequestId && !code.trim())) return
    setState({ kind: 'pending' })
    try {
      if (browserRequestId) {
        const result = await completeBrowserCliLogin({ data: { requestId: browserRequestId } })
        setState({
          kind: 'callback-handoff',
          callbackUrl: parseCliCallbackHandoffUrl(result.callback_url),
          fallbackAvailable: false,
        })
      } else {
        await completeCliLogin({ data: { code } })
        setCode('')
        setState({ kind: 'complete' })
      }
    } catch (error) {
      setState({
        kind: 'error',
        message: error instanceof Error ? error.message : 'CLI authorization failed',
      })
    }
  }

  const authorized = state.kind === 'complete' || state.kind === 'callback-handoff'
  const pending = state.kind === 'pending'
  return (
    <AccessLayout contextLabel="CLI login">
      <PageHeader
        description={authorized
          ? 'Return to your terminal to continue.'
          : 'Only continue if you started this sign-in yourself.'}
        title={authorized ? 'Terminal authorized' : 'Authorize this terminal?'}
      />
      <div className="space-y-5">
        {state.kind === 'error' && (
          <PageErrorAlert title="Terminal authorization failed">{state.message}</PageErrorAlert>
        )}
        {state.kind === 'callback-handoff' && (
          <div className="space-y-3 text-sm" role="status">
            {state.fallbackAvailable ? (
              <>
                <p>If your terminal is still waiting, finish the local callback manually.</p>
                <Button asChild variant="secondary">
                  <a href={state.callbackUrl}>Finish terminal login</a>
                </Button>
              </>
            ) : (
              <p className="flex items-center gap-2"><LoaderCircle className="size-4 animate-spin" />Connecting to your local CLI…</p>
            )}
          </div>
        )}
        {authorized ? (
          <Button asChild>
            <Link hash="cli-access" to="/settings">Manage sessions <ArrowRight /></Link>
          </Button>
        ) : (
          <>
            <dl className="space-y-5 text-sm leading-6">
              <div className="grid gap-1 sm:grid-cols-[7rem_minmax(0,1fr)]">
                <dt className="font-medium">Account</dt>
                <dd>
                  {!isLoaded ? <BlockSkeleton className="h-5 w-40" /> : user
                    ? user.primaryEmailAddress?.emailAddress ?? user.fullName ?? user.id
                    : 'Sign in to choose an account.'}
                </dd>
              </div>
              <div className="grid gap-1 sm:grid-cols-[7rem_minmax(0,1fr)]">
                <dt className="font-medium">Terminal</dt>
                <dd>
                  {browserRequestId
                    ? 'Continue only if Scope opened this browser from a terminal on this device.'
                    : 'The device showing your login code. Never enter a code sent by someone else.'}
                </dd>
              </div>
              <div className="grid gap-1 sm:grid-cols-[7rem_minmax(0,1fr)]">
                <dt className="font-medium">Permissions</dt>
                <dd>
                  <TerminalPermissions />
                  <p className="mt-2">
                    Revoke access anytime in{' '}
                    <Link className="text-success-strong hover:underline" hash="cli-access" to="/settings">account settings</Link>.
                  </p>
                </dd>
              </div>
            </dl>
            <form className="space-y-5 border-t border-border pt-5" onSubmit={event => {
              event.preventDefault()
              void authorize()
            }}>
              {user && !browserRequestId && (
                <label className="block text-sm font-medium">
                  Terminal login code
                  <Input
                    autoCapitalize="characters"
                    autoComplete="one-time-code"
                    className="mt-2 block max-w-sm font-mono tracking-wide uppercase"
                    disabled={pending}
                    id="cli-login-code"
                    onChange={event => setCode(event.target.value)}
                    placeholder="A1B2-C3D4-E5F6-A7B8"
                    required
                    value={code}
                  />
                </label>
              )}
              <div className="flex flex-wrap items-center gap-2">
                {!isLoaded ? <BlockSkeleton className="h-9 w-40" /> : user ? (
                  <Button disabled={pending || (!browserRequestId && !code.trim())} type="submit">
                    {pending ? <LoaderCircle className="animate-spin" /> : <KeyRound aria-hidden />}
                    {pending ? 'Authorizing…' : 'Authorize terminal'}
                  </Button>
                ) : (
                  <Button asChild>
                    <Link params={{ _splat: '' }} search={{ redirect_url: href }} to="/sign-in/$">
                      Sign in and return <ArrowRight />
                    </Link>
                  </Button>
                )}
                {!pending && <Button asChild variant="secondary"><Link to="/">Cancel</Link></Button>}
              </div>
            </form>
          </>
        )}
      </div>
    </AccessLayout>
  )
}

type CliLoginRouteState =
  | { kind: 'idle' }
  | { kind: 'pending' }
  | {
      kind: 'callback-handoff'
      callbackUrl: string
      fallbackAvailable: boolean
    }
  | { kind: 'complete' }
  | { kind: 'error'; message: string }
