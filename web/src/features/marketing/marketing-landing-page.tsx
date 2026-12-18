import { captureMarketingCtaClick } from '@/analytics/diagnostics'
import type { CliInstallState } from '@/api/types'
import { PublicPage } from '@/components/public-page'
import { sourceUrl } from '@/components/site-footer'
import { Button } from '@/components/ui/button'
import { FirstRepositoryWalkthrough } from '@/features/home/first-repository-walkthrough'
import { Link } from '@tanstack/react-router'
import { ArrowUpRight, Terminal } from 'lucide-react'
import { useEffect, useRef, useState, type RefObject } from 'react'
import { HeroTiles } from './hero-tiles'
import { LandingStage, type StagePanel } from './landing-stage'
import './marketing-landing-page.css'

export function MarketingLandingPage(props: CliInstallState) {
  const [platform, setPlatform] = useState(props.initialCliPlatform)
  const [panel, setPanel] = useState<StagePanel>('views')
  const landing = useRef<HTMLDivElement>(null)
  useFooterHeight(landing)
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
      <div className="landing" ref={landing}>
        <section className="landing-hero relative flex min-h-[calc(100svh-4rem)] flex-col justify-center pt-10 pb-28 sm:min-h-[calc(100svh-5rem)] portrait:justify-start portrait:pt-[12svh]">
          <HeroTiles />
          <div data-hero-content>
          <h1>
            Share part of a repository.<br className="max-[389px]:hidden" /> Keep the rest{' '}
            <span className="landing-private">private.</span>
          </h1>
          <div className="mt-6 flex flex-col gap-6 sm:mt-8 md:flex-row md:items-end md:justify-between">
            <p className="max-w-[46ch] text-base leading-7 text-pretty text-muted-foreground sm:text-lg">
              Give contributors a view of the files they need. They propose changes. You decide what to merge.
            </p>
            <div className="flex flex-wrap items-center gap-x-5 gap-y-3">
              <Button asChild className="h-11 px-5 text-[15px]">
                <a href="#tour" onClick={() => { captureMarketingCtaClick({ action: 'scroll_install', platform }); setPanel('setup') }}>
                  <Terminal aria-hidden /> Set up Scope
                </a>
              </Button>
            </div>
          </div>
          </div>
          <ScrollCue />
        </section>
        <LandingStage
          onPanel={setPanel}
          panel={panel}
          setup={<FirstRepositoryWalkthrough {...props} initialCliPlatform={platform} onPlatformChange={setPlatform} />}
        />
      </div>
    </PublicPage>
  )
}

function ScrollCue() {
  const [scrolled, setScrolled] = useState(false)
  useEffect(() => {
    const update = () => setScrolled(window.scrollY > 24)
    update()
    window.addEventListener('scroll', update, { passive: true })
    return () => window.removeEventListener('scroll', update)
  }, [])
  return (
    <a
      aria-hidden={scrolled || undefined}
      aria-label="Scroll to the example"
      className="landing-scroll-cue absolute bottom-6 left-1/2 flex -translate-x-1/2 flex-col items-center gap-2.5 rounded-sm px-2 pt-1 text-[11px] font-medium tracking-[0.14em] text-muted-foreground uppercase hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
      data-hidden={scrolled ? true : undefined}
      href="#tour"
      tabIndex={scrolled ? -1 : undefined}
    >
      Scroll
      <span aria-hidden className="landing-scroll-line" />
    </a>
  )
}

function useFooterHeight(landing: RefObject<HTMLDivElement | null>) {
  useEffect(() => {
    const footer = landing.current?.closest('main')?.nextElementSibling
    if (!(footer instanceof HTMLElement) || !landing.current) return
    const root = landing.current
    const observer = new ResizeObserver(() => root.style.setProperty('--landing-footer', `${footer.offsetHeight}px`))
    observer.observe(footer)
    return () => observer.disconnect()
  }, [landing])
}
