import { forceSignedOut } from '@/auth-mode'
import { Button } from '@/components/ui/button'
import { Link } from '@tanstack/react-router'
import { AuthLayout, useAuthReturnPath } from './auth-layout'

export type AuthAction = 'sign-in' | 'sign-up'

const AUTH_ACTION_LABELS: Record<AuthAction, string> = {
  'sign-in': 'Sign in',
  'sign-up': 'Sign up',
}

export function AuthFailureState({ action }: { action: AuthAction }) {
  const label = AUTH_ACTION_LABELS[action]
  return (
    <>
      <div role="alert">
        <h2 className="text-base font-semibold tracking-tight">{label} unavailable</h2>
        <p className="mt-2 text-sm leading-6 text-muted-foreground">
          {forceSignedOut
            ? `${label} is disabled in this preview. You can still browse public repositories.`
            : `The ${label.toLowerCase()} form could not load. Try again to continue.`}
        </p>
      </div>
      <div className="mt-5 flex flex-wrap gap-2">
        {!forceSignedOut && (
          <Button onClick={() => window.location.reload()}>Try again</Button>
        )}
        <Button asChild variant="secondary">
          <Link to="/">Back to Scope</Link>
        </Button>
      </div>
    </>
  )
}

export function AuthRouteError({ action }: { action: AuthAction }) {
  const returnPath = useAuthReturnPath()
  return (
    <AuthLayout action={action} returnPath={returnPath}>
      <AuthFailureState action={action} />
    </AuthLayout>
  )
}
