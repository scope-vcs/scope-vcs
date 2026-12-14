import { AppShell } from '@/components/app-shell'
import { ApplicationTopbar } from '@/components/application-topbar'
import { PageContent, PageHeader } from '@/components/page-header'
import { Button } from '@/components/ui/button'
import { useAuth, useClerk } from '@clerk/tanstack-react-start'
import { Link, useLocation } from '@tanstack/react-router'
import { ArrowRight } from 'lucide-react'

export function RouteNotFoundPage() {
  return (
    <AppShell header={<ApplicationTopbar />}>
      <PageContent>
        <div className="mx-auto max-w-[490px] sm:pt-6">
          <p className="mb-3 font-mono text-xs tracking-wider text-muted-foreground uppercase">404 · Page unavailable</p>
          <PageHeader
            title="We couldn’t open this page"
            description="The link may have changed or you may need another account."
          />
          <RecoveryActions />
          <section className="mt-8 border-t border-border pt-5">
            <h2 className="text-lg font-semibold tracking-tight">Have an invitation?</h2>
            <p className="mt-2 text-sm leading-6 text-muted-foreground">
              Sign in with the address that received it. If the link has expired, ask the sender for a new one.
            </p>
          </section>
        </div>
      </PageContent>
    </AppShell>
  )
}

export function RecoveryActions({ retry = false }: { retry?: boolean }) {
  const { isLoaded, isSignedIn } = useAuth()
  const clerk = useClerk()
  const href = useLocation({ select: location => location.href })
  return (
    <div className="mt-6 flex flex-wrap items-center gap-2">
      {retry && <Button onClick={() => window.location.reload()} type="button">Try again</Button>}
      {isLoaded && !isSignedIn && (
        <Button asChild variant={retry ? 'secondary' : 'default'}>
          <Link params={{ _splat: '' }} search={{ redirect_url: href }} to="/sign-in/$">
            Sign in and return <ArrowRight aria-hidden />
          </Link>
        </Button>
      )}
      {isSignedIn && !retry && (
        <Button
          onClick={() => void clerk.signOut({ redirectUrl: `/sign-in?redirect_url=${encodeURIComponent(href)}` })}
          type="button"
        >
          Sign out and switch accounts
        </Button>
      )}
      <Button asChild variant="secondary"><Link to="/">Home</Link></Button>
    </div>
  )
}
