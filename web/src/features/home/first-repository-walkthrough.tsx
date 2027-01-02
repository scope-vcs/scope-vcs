import type { CliInstallState } from '@/api/types'
import type { GitHubAuthorizeResponse } from '@/api/types.generated'
import { CliInstallCommand } from '@/components/cli-install-command'
import { CopyableCodeBlock } from '@/components/copyable-code-block'
import { GitHubMark } from '@/components/github-mark'
import { Button } from '@/components/ui/button'
import { openGitHubAuthorization } from '@/features/github/github-authorization'
import { SetupSteps } from '@/features/onboarding/file-choices'
import { SampleProject } from '@/features/onboarding/sample-project'
import { useSettingsAction } from '@/features/repo-detail/use-settings-action'
import { Link } from '@tanstack/react-router'
import { ArrowLeft, ArrowRight, Download, FlaskConical, LoaderCircle, LockKeyhole, Terminal, Upload, type LucideIcon } from 'lucide-react'
import { useId, useState, type ReactNode } from 'react'

export function FirstRepositoryWalkthrough(props: CliInstallState & {
  owner?: string
  startImport?: () => Promise<GitHubAuthorizeResponse>
  finishLater?: () => void
}) {
  const { startImport, finishLater } = props
  const privacyId = useId()
  const [mode, setMode] = useState<'choose' | 'sample' | 'local'>('choose')
  const { act, errorAlert, pending } = useSettingsAction<'import'>()
  if (!startImport) return <LocalSetup {...props} />
  const choices = [
    { icon: Terminal, label: 'Push from your computer', action: () => setMode('local') },
    { icon: FlaskConical, label: 'Try a sample project', action: () => setMode('sample') },
  ]
  return (
    <section id="install" className={mode === 'sample' ? 'mx-auto max-w-3xl py-6' : 'mx-auto max-w-xl py-6'}>
      {mode === 'sample' ? (
        <>
          <div className="mb-5 flex flex-wrap items-center justify-between gap-x-4 gap-y-1">
            <h2 className="page-title">Try zones and views</h2>
            <p className="flex items-center gap-1.5 text-[13px] text-muted-foreground"><FlaskConical aria-hidden className="size-4" />Only in your browser</p>
          </div>
          <SampleProject finish={<Button type="button" onClick={() => setMode('choose')}>Use my own project <ArrowRight /></Button>} />
        </>
      ) : (
        <>
          <SetupSteps step={1} />
          {mode === 'local' ? (
            <>
              <Button type="button" variant="ghost" onClick={() => setMode('choose')}><ArrowLeft /> Back</Button>
              <LocalSetup {...props} />
            </>
          ) : (
            <>
              <h2 className="page-title mb-5">Bring your project to Scope</h2>
              <Button
                aria-describedby={privacyId}
                className="h-14 w-full gap-2.5 text-base"
                disabled={!!pending}
                onClick={() => void act('import', 'Could not open GitHub', () => openGitHubAuthorization(startImport), true)}
                type="button"
              >
                {pending ? <><LoaderCircle className="animate-spin" />Opening GitHub…</> : <><GitHubMark className="size-5" />Import from GitHub</>}
              </Button>
              <p className="mt-3 flex items-center justify-center gap-2 text-sm text-success-strong" id={privacyId}>
                <LockKeyhole className="size-4 shrink-0" />Private until you publish
              </p>
              {errorAlert && <div className="mt-4">{errorAlert}</div>}
              <div className="mt-8 grid gap-3 sm:grid-cols-2">
                {choices.map(({ icon: Icon, label, action }) => (
                  <button key={label} className="flex min-h-14 items-center gap-3 rounded-lg border px-4 text-left text-sm font-medium hover:bg-muted disabled:opacity-45" type="button" onClick={action} disabled={!!pending}>
                    <Icon aria-hidden className="size-5 shrink-0 text-muted-foreground" />{label}
                  </button>
                ))}
              </div>
              <Button className="mt-4" type="button" variant="ghost" onClick={finishLater}>Finish later</Button>
            </>
          )}
        </>
      )}
    </section>
  )
}

function LocalStep({ children, icon: Icon, title }: { children: ReactNode; icon: LucideIcon; title: string }) {
  return (
    <li className="relative grid grid-cols-[2rem_minmax(0,1fr)] gap-x-3 pb-7 before:absolute before:top-8 before:bottom-0 before:left-4 before:w-px before:bg-border">
      <span className="grid size-8 place-items-center rounded-full border"><Icon aria-hidden className="size-4" /></span>
      <div className="min-w-0 space-y-3">
        <h4 className="pt-1.5 leading-5 font-medium">{title}</h4>
        {children}
      </div>
    </li>
  )
}

function LocalSetup({ cliInstallCommands, initialCliPlatform, owner }: CliInstallState & { owner?: string }) {
  return (
    <div className="mx-auto max-w-xl py-6 text-sm">
      <h3 className="mb-5 text-xl font-semibold tracking-tight">Push a private copy</h3>
      <ol>
        <LocalStep icon={Download} title="Install Scope">
          <CliInstallCommand commands={cliInstallCommands} initialPlatform={initialCliPlatform} />
        </LocalStep>
        <LocalStep icon={LockKeyhole} title="In your project folder, check that files start private">
          <CopyableCodeBlock copyLabel="Copy setup commands" value={'scope init\nscope status\nscope visibility show'} />
        </LocalStep>
        <LocalStep icon={Upload} title="Push your latest commit">
          <CopyableCodeBlock copyLabel="Copy push command" value="scope push --main" />
        </LocalStep>
        <li className="pl-11">
          <Button asChild>
            {owner ? <Link params={{ owner }} reloadDocument to="/$owner">Set up views <ArrowRight /></Link>
              : <Link params={{ _splat: '' }} search={{ redirect_url: '/' }} to="/sign-in/$">Set up views <ArrowRight /></Link>}
          </Button>
        </li>
      </ol>
    </div>
  )
}
