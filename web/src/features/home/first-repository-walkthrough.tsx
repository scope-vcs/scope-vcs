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
}: CliInstallState & {
  onPlatformChange?: (platform: CliPlatform) => void
  owner?: string
}) {
  const [current, setCurrent] = useState(0)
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
      instruction: 'In your Git checkout, run this to create a private repository and add its remote.',
      content: <CopyableCodeBlock copyLabel="Copy init command" value="scope init" />,
    },
    {
      title: 'Check what you’ll push',
      instruction: 'Commit your changes first. Only the full view can read them by default.',
      content: <CopyableCodeBlock copyLabel="Copy review commands" value={'git show --stat HEAD\nscope visibility show'} />,
    },
    {
      title: 'Push your first version',
      instruction: 'Keep the default visibility rules. Confirm the destination before publishing to main.',
      content: <CopyableCodeBlock copyLabel="Copy push command" value="scope push --main" />,
    },
    {
      title: 'Verify the shared view',
      instruction: 'In Code, select the view and check its files. Invite people from Settings.',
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
    <section aria-labelledby="first-repository-title" className="mx-auto max-w-[700px] scroll-mt-6 outline-none" id="install" tabIndex={-1}>
      <h2 className="text-2xl font-semibold tracking-tight" id="first-repository-title">Set up a repository</h2>
      <ol className="mt-5 divide-y divide-border border-y border-border">
        {steps.map(({ title, instruction, content }, index) => (
          <li key={title}>
            <h3>
              <button
                aria-controls={`setup-step-${index}`}
                aria-expanded={current === index}
                className="group flex w-full items-center gap-3 py-4 text-left text-[15px] font-medium hover:text-success-strong"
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
      {owner && (
        <Link className="mt-4 inline-block text-sm text-success-strong hover:underline" hash="cli-access" to="/settings">
          Manage terminal sessions
        </Link>
      )}
    </section>
  )
}
