import { PublicPage } from '@/components/public-page'
import { Button } from '@/components/ui/button'
import { Link, useLocation } from '@tanstack/react-router'
import { useState, type ReactNode } from 'react'
import type { AuthAction } from './auth-failure-state'
import { authDestination, authReturnPath } from './return-path'

export function useAuthReturnPath() {
  const search = useLocation({ select: location => location.searchStr })
  const [returnPath] = useState(() => authReturnPath(new URLSearchParams(search).get('redirect_url')))
  return returnPath
}

export function AuthLayout({
  action,
  children,
  returnPath,
}: {
  action: AuthAction
  children: ReactNode
  returnPath: string
}) {
  const creating = action === 'sign-up'
  return (
    <PublicPage actions={(
      <Button asChild size="sm" variant="secondary">
        <Link
          params={{ _splat: '' }}
          search={{ redirect_url: returnPath }}
          to={creating ? '/sign-in/$' : '/sign-up/$'}
        >
          {creating ? 'Sign in' : 'Create account'}
        </Link>
      </Button>
    )}>
      <section
        aria-labelledby="auth-title"
        className="grid max-w-[420px] items-start gap-7 py-10 [overflow-wrap:anywhere] md:max-w-[900px] md:grid-cols-[1fr_minmax(0,420px)] md:gap-12 md:py-[12vh]"
      >
        <header>
          <h1 className="text-3xl leading-tight font-semibold tracking-[-.045em] text-balance lg:text-4xl" id="auth-title">
            {creating ? 'Create your account' : 'Sign in to Scope'}
          </h1>
          <p className="mt-3 max-w-[35ch] text-[15px] leading-6 text-pretty text-muted-foreground">
            {creating && 'Next, bring a private project to Scope or practice with an example. '}
            {(!creating || returnPath !== '/') && `Continue to ${authDestination(returnPath)}.`}
          </p>
        </header>
        <div className="min-w-0">
          {children}
          {creating && (
            <p className="mt-5 text-[13px] leading-5 text-pretty text-muted-foreground">
              By creating an account, you agree to the{' '}
              <Link className="text-success-strong hover:underline" to="/terms">Terms of service</Link> and{' '}
              <Link className="text-success-strong hover:underline" to="/privacy">Privacy policy</Link>.
            </p>
          )}
        </div>
      </section>
    </PublicPage>
  )
}
