import { captureMarketingCtaClick } from '@/analytics/diagnostics'
import type { CliInstallState } from '@/api/types'
import { CliInstallCommand } from '@/components/cli-install-command'
import { CopyableCodeBlock } from '@/components/copyable-code-block'
import { PublicFooter, PublicHeader, publicColumn } from '@/components/public-page'
import { sourceUrl } from '@/components/site-footer'
import { Link } from '@tanstack/react-router'
import { ArrowUpRight, ChevronDown, Terminal } from 'lucide-react'
import { useState } from 'react'
import { RepositoryViewsDemo } from './repository-views-demo'
import './marketing-landing-page.css'

export function MarketingLandingPage({ cliInstallCommands, initialCliPlatform }: CliInstallState) {
  const [platform, setPlatform] = useState(initialCliPlatform)

  return (
    <div className="landing min-h-dvh bg-background font-sans text-foreground antialiased">
      <a className="fixed left-4 top-2 z-10 -translate-y-[150%] bg-foreground px-4 py-2 text-background focus:translate-y-0" href="#main-content">
        Skip to content
      </a>
      <div className={publicColumn}>
        <PublicHeader logoClassName="h-7 max-sm:h-6">
          <Link className="rounded-[10px] border border-border px-4 py-2 text-sm font-medium hover:border-foreground" params={{ _splat: '' }} search={{ redirect_url: '/' }} to="/sign-in/$" viewTransition>
            Sign in
          </Link>
        </PublicHeader>
        <main className="outline-none" id="main-content" tabIndex={-1}>
          <section className="landing-hero text-center">
            <h1>One repository. <span>Many ways to contribute.</span></h1>
            <p>
              Share just the code you want help with.{' '}
              <span>Contributors propose fixes. You decide what to merge.</span>
            </p>
            <div className="mt-7 flex items-center justify-center gap-6 text-[15px] font-medium max-sm:gap-4 max-sm:text-sm">
              <a
                className="inline-flex min-h-12 items-center gap-2.5 rounded-[10px] bg-foreground px-5 text-background hover:opacity-85 max-sm:px-4"
                href="#install"
                onClick={() => captureMarketingCtaClick({ action: 'scroll_install', platform })}
              >
                <Terminal aria-hidden className="size-[18px]" /> Install Scope
              </a>
              <a className="inline-flex min-h-11 items-center gap-1.5 hover:text-success-strong" href={sourceUrl}>
                Explore a repo <ArrowUpRight aria-hidden className="size-4" />
              </a>
            </div>
          </section>
          <RepositoryViewsDemo />
          <section className="landing-details" id="install" tabIndex={-1}>
            <div>
              <h2>Get started in minutes.</h2>
              <ol>
                <li>Install Scope from your terminal.</li>
                <li>Run <code>scope init</code> in your Git repository.</li>
                <li>
                  <details className="group">
                    <summary className="inline-flex cursor-pointer items-center gap-1.5 text-success-strong hover:underline">
                      Create your first view
                      <ChevronDown aria-hidden className="size-4 group-open:rotate-180" />
                    </summary>
                    <p className="my-3 text-sm">Label the files you want to share as <code>docs</code> in the editor. The Guides view stays local until you publish it.</p>
                    <CopyableCodeBlock
                      copyLabel="Copy Guides view commands"
                      value={'scope view add-zone docs\nscope view add guides --name Guides --zone docs\nscope visibility edit'}
                    />
                  </details>
                </li>
              </ol>
            </div>
            <CliInstallCommand
              codeBlockClassName="landing-command border-0 py-2 shadow-none [&_pre]:pr-14 [&_pre]:sm:text-sm"
              commands={cliInstallCommands}
              initialPlatform={initialCliPlatform}
              onPlatformChange={setPlatform}
              platform={platform}
            />
          </section>
        </main>
        <PublicFooter label="Project" />
      </div>
    </div>
  )
}
