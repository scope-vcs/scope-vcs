import type { CliInstallState, CliPlatform } from '@/api/types'
import type { GitHubAuthorizeResponse } from '@/api/types.generated'
import { CliInstallCommand } from '@/components/cli-install-command'
import { CopyableCodeBlock } from '@/components/copyable-code-block'
import { Button } from '@/components/ui/button'
import { Link } from '@tanstack/react-router'
import { openGitHubAuthorization } from '@/features/github/github-authorization'
import { useSettingsAction } from '@/features/repo-detail/use-settings-action'
import { ArrowRight, ChevronDown, Download, LoaderCircle } from 'lucide-react'
import { useState } from 'react'

export function FirstRepositoryWalkthrough({
  cliInstallCommands,
  initialCliPlatform,
  onPlatformChange,
  owner,
  hasRepositories = false,
  startImport,
}: CliInstallState & {
  onPlatformChange?: (platform: CliPlatform) => void
  owner?: string
  hasRepositories?: boolean
  startImport?: () => Promise<GitHubAuthorizeResponse>
}) {
  const [current, setCurrent] = useState(hasRepositories ? 1 : 0)
  const steps = [
    {
      title: 'Install Scope',
      content: (
        <CliInstallCommand
          commands={cliInstallCommands}
          initialPlatform={initialCliPlatform}
          onPlatformChange={onPlatformChange}
          platform={onPlatformChange ? initialCliPlatform : undefined}
        />
      ),
    },
    {
      title: 'Connect your Git repository',
      instruction: 'Choose a name and sign in if prompted. Scope adds a Git remote without uploading files.',
      content: <CopyableCodeBlock copyLabel="Copy init command" value="scope init" />,
    },
    {
      title: 'Check what you’ll push',
      instruction: 'Commit your changes, then check the destination, files and visibility rules. Files start in the Private view.',
      content: (
        <CopyableCodeBlock
          copyLabel="Copy review commands"
          value={'scope status\ngit ls-tree -r --name-only HEAD\nscope visibility show'}
        />
      ),
    },
    {
      title: 'Push your first version',
      instruction: 'This publishes your current commit to main on Scope. Keep the default visibility rules for the first push.',
      content: <CopyableCodeBlock copyLabel="Copy push command" value="scope push --main" />,
    },
    {
      title: 'Verify access',
      instruction: 'Open the repository and check the files in each view before inviting people from Settings.',
      content: owner ? (
        <Button asChild>
          <Link params={{ owner }} reloadDocument to="/$owner">Refresh repositories <ArrowRight /></Link>
        </Button>
      ) : (
        <Button asChild>
          <Link params={{ _splat: '' }} search={{ redirect_url: '/' }} to="/sign-in/$">
            Open your repositories <ArrowRight />
          </Link>
        </Button>
      ),
    },
  ]

  return (
    <section aria-labelledby="first-repository-title" className="scroll-mt-8 border-t border-border py-8 outline-none md:py-12" id="install" tabIndex={-1}>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="text-xl font-semibold tracking-tight sm:text-2xl" id="first-repository-title">Set up a repository</h2>
        {owner && (
          <Link className="text-sm text-success-strong hover:underline" hash="cli-access" to="/settings">
            Manage terminal sessions
          </Link>
        )}
      </div>
      {startImport && (
        <>
          <GitHubImportStart start={startImport} />
          <h3 className="mt-8 font-semibold tracking-tight">Or push from a Git checkout</h3>
        </>
      )}
      <p className="mt-2 max-w-[62ch] text-sm leading-6 text-pretty text-muted-foreground">
        Run these commands in your Git checkout. You choose which files to share after the first push.
      </p>
      <ol className="mt-5 md:grid md:grid-cols-2 md:gap-x-8 lg:gap-x-20">
        {steps.map(({ title, instruction, content }, index) => (
          <li className="md:contents" key={title}>
            <h3 className="md:col-start-1">
              <button
                aria-controls={`setup-step-${index}`}
                aria-expanded={current === index}
                className="group flex min-h-12 w-full scroll-mt-8 items-center gap-3 text-left text-sm text-muted-foreground hover:text-foreground aria-expanded:font-semibold aria-expanded:text-foreground sm:text-[15px]"
                id={`setup-heading-${index}`}
                onClick={() => setCurrent(current === index ? -1 : index)}
                type="button"
              >
                <span aria-hidden className="font-mono text-xs font-medium group-aria-expanded:text-success-strong">0{index + 1}</span>
                {title}
                <ChevronDown aria-hidden className="ml-auto size-4 shrink-0 max-md:group-aria-expanded:rotate-180 md:-rotate-90 md:opacity-0 md:group-hover:opacity-100 md:group-aria-expanded:text-success-strong md:group-aria-expanded:opacity-100" />
              </button>
            </h3>
            <div
              aria-labelledby={`setup-heading-${index}`}
              className="min-w-0 space-y-4 pt-2 pb-5 md:col-start-2 md:row-start-1 md:row-end-6 md:self-start md:pb-0"
              hidden={current !== index}
              id={`setup-step-${index}`}
              role="region"
            >
              {instruction && <p className="max-w-[56ch] text-sm leading-6 text-pretty">{instruction}</p>}
              {content}
              {index < steps.length - 1 && (
                <Button
                  aria-label={`Next step, ${steps[index + 1]?.title}`}
                  onClick={() => {
                    setCurrent(index + 1)
                    document.getElementById(`setup-heading-${index + 1}`)?.focus()
                  }}
                  type="button"
                  variant="secondary"
                >
                  Next <ArrowRight aria-hidden />
                </Button>
              )}
            </div>
          </li>
        ))}
      </ol>
    </section>
  )
}

function GitHubImportStart({ start }: { start: () => Promise<GitHubAuthorizeResponse> }) {
  const { act, errorAlert, pending } = useSettingsAction<'import'>()
  return (
    <div className="mt-4 space-y-4">
      <Button
        disabled={pending !== null}
        onClick={() => void act('import', 'GitHub could not be opened', () => openGitHubAuthorization(start), true)}
        type="button"
      >
        {pending ? <LoaderCircle className="animate-spin" /> : <Download />}
        Import from GitHub
      </Button>
      {errorAlert}
    </div>
  )
}
