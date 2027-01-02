import type { CliInstallState } from '@/api/types'
import { PublicPage } from '@/components/public-page'
import { Button } from '@/components/ui/button'
import { FirstRepositoryWalkthrough } from '@/features/home/first-repository-walkthrough'
import { Link } from '@tanstack/react-router'
import { Volume2, VolumeX } from 'lucide-react'
import { useState } from 'react'
import { GetStarted } from './get-started'
import { Opening } from './opening'
import './marketing-landing-page.css'

export function MarketingLandingPage(props: CliInstallState) {
  const [sound, setSound] = useState(false)
  return (
    <div className="landing">
      <PublicPage
        actions={(
          <>
            <button
              aria-label="Sound"
              aria-pressed={sound}
              className="-mr-3 grid size-11 place-items-center text-muted-foreground hover:text-foreground aria-pressed:text-success-strong"
              onClick={() => setSound(!sound)}
              title={sound ? 'Turn sound off' : 'Turn sound on'}
              type="button"
            >
              {sound ? <Volume2 aria-hidden className="size-4" /> : <VolumeX aria-hidden className="size-4" />}
            </button>
            <Button asChild size="sm" variant="secondary">
              <Link params={{ _splat: '' }} search={{ redirect_url: '/' }} to="/sign-in/$" viewTransition>
                Sign in
              </Link>
            </Button>
          </>
        )}
        footerLabel="Project"
        headerClassName="dark relative z-10 text-foreground"
      >
        <Opening sound={sound} />
        <GetStarted />
        <details id="install" className="border-t py-6"><summary className="cursor-pointer font-medium">Prefer the terminal? Set up Scope with Git</summary><FirstRepositoryWalkthrough {...props} /></details>
      </PublicPage>
    </div>
  )
}
