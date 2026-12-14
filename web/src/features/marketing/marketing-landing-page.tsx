import { captureMarketingCtaClick } from '@/analytics/diagnostics'
import type { CliInstallState } from '@/api/types'
import { PublicFooter, PublicHeader, publicColumn } from '@/components/public-page'
import { sourceUrl } from '@/components/site-footer'
import { Button } from '@/components/ui/button'
import { FirstRepositoryWalkthrough } from '@/features/home/first-repository-walkthrough'
import { Link } from '@tanstack/react-router'
import { ArrowUpRight, Terminal } from 'lucide-react'
import { useState } from 'react'
import { RepositoryViewsDemo } from './repository-views-demo'
import './marketing-landing-page.css'

export function MarketingLandingPage(props: CliInstallState) {
  const [platform, setPlatform] = useState(props.initialCliPlatform)
  return (
    <div className="landing min-h-dvh bg-background font-sans text-foreground antialiased">
      <a className="fixed left-4 top-2 z-10 -translate-y-[150%] bg-foreground px-4 py-2 text-background focus:translate-y-0" href="#main-content">
        Skip to content
      </a>
      <div className={publicColumn}>
        <PublicHeader logoClassName="h-7 max-sm:h-6">
          <Button asChild variant="secondary">
            <Link params={{ _splat: '' }} search={{ redirect_url: '/' }} to="/sign-in/$" viewTransition>
              Sign in
            </Link>
          </Button>
        </PublicHeader>
        <main className="mx-auto max-w-[1040px] outline-none" id="main-content" tabIndex={-1}>
          <section className="landing-hero text-center">
            <h1>Share part of a repository.<br /><span className="text-success-strong">Keep the rest private.</span></h1>
            <p>Choose the files someone can see. They propose a fix and you decide what merges.</p>
            <div className="flex flex-wrap items-center justify-center gap-2">
              <Button asChild className="h-11 sm:px-5">
                <a
                  href="#install"
                  onClick={() => captureMarketingCtaClick({ action: 'scroll_install', platform })}
                >
                  <Terminal aria-hidden /> Get started
                </a>
              </Button>
              <Button asChild className="h-11 sm:px-5" variant="ghost">
                <a href={sourceUrl}>Explore Scope <ArrowUpRight aria-hidden /></a>
              </Button>
            </div>
          </section>
          <RepositoryViewsDemo />
          <div className="border-y border-border py-8">
            <FirstRepositoryWalkthrough {...props} initialCliPlatform={platform} onPlatformChange={setPlatform} />
          </div>
        </main>
        <PublicFooter label="Project" />
      </div>
    </div>
  )
}
