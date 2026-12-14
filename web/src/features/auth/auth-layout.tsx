import { PublicFooter, PublicHeader, publicColumn } from '@/components/public-page'
import { Button } from '@/components/ui/button'
import { cn } from '@/lib/utils'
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
    <div className="flex min-h-dvh flex-col bg-background text-foreground">
      <div className={publicColumn}>
        <PublicHeader>
          <Button asChild variant="secondary">
            <Link
              params={{ _splat: '' }}
              search={{ redirect_url: returnPath }}
              to={creating ? '/sign-in/$' : '/sign-up/$'}
            >
              {creating ? 'Sign in' : 'Create account'}
            </Link>
          </Button>
        </PublicHeader>
      </div>
      <main className={cn(publicColumn, 'flex-1 pt-9 pb-16 sm:pt-16')}>
        <section aria-labelledby="auth-title" className="mx-auto w-full max-w-[420px] [overflow-wrap:anywhere]">
          <h1 className="text-3xl leading-tight font-semibold tracking-[-.045em] sm:text-4xl" id="auth-title">
            {creating ? 'Create your account' : 'Sign in to Scope'}
          </h1>
          <p className="mt-2 mb-7 text-[15px] leading-6 text-muted-foreground">
            {creating && 'Your first repository starts private. You choose what to share. '}
            {(!creating || returnPath !== '/') && `Continue to ${authDestination(returnPath)}.`}
          </p>
          {children}
          {creating && (
            <p className="mt-5 border-t border-border pt-4 text-[13px] leading-5 text-muted-foreground">
              By creating an account, you agree to the{' '}
              <Link className="text-success-strong hover:underline" to="/terms">Terms of service</Link> and{' '}
              <Link className="text-success-strong hover:underline" to="/privacy">Privacy policy</Link>.
            </p>
          )}
        </section>
      </main>
      <div className={publicColumn}>
        <PublicFooter />
      </div>
    </div>
  )
}
