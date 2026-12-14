import { forceSignedOut } from '@/auth-mode'
import { ClerkFailed, ClerkLoaded, ClerkLoading, SignIn, SignUp } from '@clerk/tanstack-react-start'
import { AuthFailureState, type AuthAction } from './auth-failure-state'
import { AuthLayout, useAuthReturnPath } from './auth-layout'
import { Entrance } from '@/components/entrance'
import { PendingSurface } from '@/components/pending-surface'
import { BlockSkeleton } from '@/components/ui/skeleton'

const authFormAppearance = {
  options: { elevation: 'flush' },
  elements: {
    rootBox: 'w-full max-w-full [&_.cl-signIn-start_.cl-header]:hidden [&_.cl-signUp-start_.cl-header]:hidden',
    footerAction: 'hidden',
    cardBox: 'w-full max-w-full',
    socialButtonsBlockButton: 'h-11',
    lastAuthenticationStrategyBadge: 'end-2.5 [transform:translateY(calc(-50%_-_2px))]',
    formFieldInput: 'h-11 max-h-none',
    formButtonPrimary: 'h-11',
  },
} as const

const AUTH_FORMS = {
  'sign-in': { loading: 'Loading sign in…', Form: SignIn },
  'sign-up': { loading: 'Loading sign up…', Form: SignUp },
} as const

export function ClerkAuthRoute({ action }: { action: AuthAction }) {
  const returnPath = useAuthReturnPath()
  const { loading, Form } = AUTH_FORMS[action]
  return (
    <AuthLayout action={action} returnPath={returnPath}>
      {forceSignedOut ? (
        <AuthFailureState action={action} />
      ) : (
        <>
          <ClerkLoading>
            <AuthLoadingState label={loading} />
          </ClerkLoading>
          <ClerkFailed>
            <AuthFailureState action={action} />
          </ClerkFailed>
          <ClerkLoaded>
            <Entrance>
              <Form
                appearance={authFormAppearance}
                forceRedirectUrl={returnPath}
                signInForceRedirectUrl={returnPath}
                signUpForceRedirectUrl={returnPath}
              />
            </Entrance>
          </ClerkLoaded>
        </>
      )}
    </AuthLayout>
  )
}

function AuthLoadingState({ label }: { label: string }) {
  return (
    <PendingSurface
      className="min-h-[220px] w-full"
      label={label}
      onRetry={() => window.location.reload()}
    >
      <div className="space-y-3">
        <BlockSkeleton className="h-11 w-full" />
        <BlockSkeleton className="h-11 w-full" />
        <BlockSkeleton className="h-11 w-full" />
      </div>
    </PendingSurface>
  )
}
