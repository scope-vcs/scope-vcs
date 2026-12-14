import type { CliInstallState, CliPlatform } from '@/api/types'
import { CliInstallCommand } from '@/components/cli-install-command'
import { CopyableCodeBlock } from '@/components/copyable-code-block'
import { Button } from '@/components/ui/button'
import { Link } from '@tanstack/react-router'
import { ArrowRight, ChevronDown } from 'lucide-react'
import { useState } from 'react'

export function FirstRepositoryWalkthrough({
  cliInstallCommands,
  initialCliPlatform,
  onPlatformChange,
  owner,
  hasRepositories = false,
}: CliInstallState & {
  onPlatformChange?: (platform: CliPlatform) => void
  owner?: string
  hasRepositories?: boolean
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
          className="max-[360px]:[&_pre]:pl-2 max-[360px]:[&_pre]:text-[11px] max-[360px]:[&_pre]:tracking-[-0.045em]"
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
    <section aria-labelledby="first-repository-title" className="grid scroll-mt-20 gap-2 outline-none md:grid-cols-2 md:gap-8" id="install" tabIndex={-1}>
      <div>
        <h2 className="text-2xl font-semibold tracking-tight md:mt-3" id="first-repository-title">Set up a repository</h2>
        <p className="mt-2 max-w-[38ch] text-sm leading-6 text-muted-foreground">
          Run these commands in your Git checkout. You choose which files to share after the first push.
        </p>
        {owner && (
          <Link className="mt-3 inline-block text-sm text-success-strong hover:underline" hash="cli-access" to="/settings">
            Manage terminal sessions
          </Link>
        )}
      </div>
      <ol className="min-w-0 divide-y divide-border">
        {steps.map(({ title, instruction, content }, index) => (
          <li key={title}>
            <h3>
              <button
                aria-controls={`setup-step-${index}`}
                aria-expanded={current === index}
                className="group flex w-full scroll-mt-20 items-center gap-3 py-4 text-left text-[15px] font-medium hover:text-success-strong"
                id={`setup-heading-${index}`}
                onClick={() => setCurrent(current === index ? -1 : index)}
                type="button"
              >
                <span aria-hidden className="font-mono text-xs text-muted-foreground">0{index + 1}</span>
                {title}
                <ChevronDown aria-hidden className="ml-auto size-4 shrink-0 group-aria-expanded:rotate-180" />
              </button>
            </h3>
            <div className="space-y-4 pb-5" hidden={current !== index} id={`setup-step-${index}`}>
              {instruction && <p className="text-sm leading-6">{instruction}</p>}
              {content}
              {index < steps.length - 1 && (
                <Button
                  aria-label={`Next step, ${steps[index + 1]?.title}`}
                  onClick={() => {
                    setCurrent(index + 1)
                    document.getElementById(`setup-heading-${index + 1}`)?.focus()
                  }}
                  type="button"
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
