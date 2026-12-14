import { captureMarketingCtaClick } from '@/analytics/diagnostics'
import type { CliInstallState } from '@/api/types'
import { PublicPage } from '@/components/public-page'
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
    <PublicPage
      actions={(
        <>
          <a className="inline-flex min-h-11 items-center gap-1 text-[13px] font-medium hover:underline" href={sourceUrl}>
            Source code <ArrowUpRight aria-hidden className="size-3.5" />
          </a>
          <Button asChild size="sm" variant="secondary">
            <Link params={{ _splat: '' }} search={{ redirect_url: '/' }} to="/sign-in/$" viewTransition>
              Sign in
            </Link>
          </Button>
        </>
      )}
      footerLabel="Project"
    >
      <div className="landing">
        <section className="grid items-center gap-5 py-10 sm:py-16 lg:grid-cols-[1fr_30%] lg:gap-10 lg:py-20">
          <h1>Share part of a repository.<br className="max-[389px]:hidden" /> Keep the rest <span className="text-success-strong">private.</span></h1>
          <div>
            <p className="max-w-[42ch] text-[15px] leading-6 text-pretty text-muted-foreground sm:text-base">
              Give contributors a view of the files they need. They propose changes. You decide what to merge.
            </p>
            <Button asChild className="mt-5 h-10 px-4">
              <a href="#install" onClick={() => captureMarketingCtaClick({ action: 'scroll_install', platform })}>
                <Terminal aria-hidden /> Set up Scope
              </a>
            </Button>
          </div>
        </section>
        <RepositoryViewsDemo />
        <FirstRepositoryWalkthrough {...props} initialCliPlatform={platform} onPlatformChange={setPlatform} />
      </div>
    </PublicPage>
  )
}
