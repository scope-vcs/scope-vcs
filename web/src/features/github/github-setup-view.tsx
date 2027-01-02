import type { ConnectRepoGitHubInput, GitHubSetupInput, ImportGitHubRepositoryInput } from '@/api/types'
import type {
  GitHubAuthorizeResponse,
  GitHubConnectionResponse,
  GitHubSetupResponse,
  RepoSummaryResponse,
} from '@/api/types.generated'
import { PageHeader } from '@/components/page-header'
import { AccessLayout } from '@/features/auth/access-layout'
import { PageErrorAlert } from '@/components/page-error-alert'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { BlockSkeleton } from '@/components/ui/skeleton'
import { resourceErrorMessage } from '@/lib/use-cached-resource'
import { SignInButton, useAuth } from '@clerk/tanstack-react-start'
import { Link } from '@tanstack/react-router'
import { ExternalLink, LoaderCircle, LogIn, Plug, RefreshCw } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import {
  RUN_IMPORT_COUNT_HINT,
  parseRunImportCount,
} from '../repo-detail/repo-github-run-import-model'
import { GitHubImportForm } from './github-import-form'
import { GitHubPublicSharingConsent } from './github-public-sharing-consent'
import {
  connectsRepository,
  githubConnectionInput,
  githubSetupStep,
  githubSetupTarget,
  type GitHubConnectionSetup,
  type GitHubSetupSearch,
  type GitHubSetupTarget,
} from './github-setup-model'

type SetupState =
  | { kind: 'starting' }
  | { kind: 'pending'; setup: GitHubSetupResponse | null }
  | { kind: 'choosing'; setup: GitHubSetupResponse; selected: number | null }
  | { kind: 'error'; message: string; setup: GitHubSetupResponse | null }
  | { kind: 'declined' }
  | { kind: 'incomplete' }

type SetupActions = {
  completeSetup: (input: GitHubSetupInput) => Promise<GitHubSetupResponse>
  connect: (input: ConnectRepoGitHubInput) => Promise<GitHubConnectionResponse>
  importRepository: (input: ImportGitHubRepositoryInput) => Promise<RepoSummaryResponse>
  onConnected: (setup: GitHubConnectionSetup) => Promise<void>
  onImported: (repo: RepoSummaryResponse) => Promise<void>
  rememberPendingTarget: (target: GitHubSetupTarget) => void
  startAuthorization: (target: GitHubSetupTarget) => Promise<GitHubAuthorizeResponse>
  takePendingTarget: () => GitHubSetupTarget | null
}

export function GitHubSetupView({ search, ...actions }: SetupActions & { search: GitHubSetupSearch }) {
  return (
    <AccessLayout contextLabel="GitHub">
      <GitHubSetup actions={actions} search={search} />
    </AccessLayout>
  )
}

function GitHubSetup({ actions, search }: { actions: SetupActions; search: GitHubSetupSearch }) {
  const { isLoaded, isSignedIn } = useAuth()
  const [state, setState] = useState<SetupState>({ kind: 'starting' })
  const started = useRef(false)

  function authorize(target: GitHubSetupTarget, setup: GitHubSetupResponse | null) {
    setState({ kind: 'pending', setup })
    startAuthorization(actions, target).catch((error: unknown) => {
      setState({ kind: 'error', message: resourceErrorMessage(error, 'GitHub could not be opened.'), setup })
    })
  }

  async function finish(setup: GitHubSetupResponse, fallback: string, work: () => Promise<void>) {
    setState({ kind: 'pending', setup })
    try {
      await work()
    } catch (error) {
      setState({ kind: 'error', message: resourceErrorMessage(error, fallback), setup })
    }
  }

  useEffect(() => {
    if (!isLoaded || !isSignedIn || started.current) return
    started.current = true
    void setupStateForStep(actions, githubSetupStep(search, actions.takePendingTarget())).then(setState)
  }, [actions, isLoaded, isSignedIn, search])

  if (state.kind === 'declined') {
    return (
      <Closed
        description="GitHub did not authorize the Scope GitHub App, so nothing was connected."
        title="GitHub authorization was cancelled"
      />
    )
  }
  if (state.kind === 'incomplete') {
    return (
      <Closed
        description="Start from New repository, or from GitHub connection in repository settings."
        title="Nothing to connect"
      />
    )
  }

  const setup = state.kind === 'starting' || !('setup' in state) ? null : state.setup
  const pending = state.kind === 'pending'
  const connection = setup && connectsRepository(setup) ? setup : null
  const importing = setup !== null && !connection

  return (
    <>
      <div>
        <PageHeader
          description={connection ? 'Choose where Scope sends requests for GitHub Actions checks.' : undefined}
          title={importing ? 'Import from GitHub' : 'Connect GitHub'}
        />
        {connection && (
          <dl className="mt-6 text-sm">
            <dt className="text-muted-foreground">Scope repository</dt>
            <dd className="mt-1 font-mono">{connection.owner_handle}/{connection.repo_name}</dd>
          </dl>
        )}
      </div>
      <div className="space-y-6 text-sm">
        {state.kind === 'error' && (!importing || setup.repositories.length === 0) && (
          <PageErrorAlert className="mt-0" title={connection ? 'Repository not connected' : 'GitHub setup failed'}>
            {state.message}
          </PageErrorAlert>
        )}
        {isLoaded && !isSignedIn && (
          <div className="space-y-3">
            <p className="leading-5 text-muted-foreground">Sign in to Scope to finish connecting.</p>
            <SignInButton mode="modal">
              <Button size="sm" type="button">
                <LogIn className="size-3.5" />
                <span>Sign in</span>
              </Button>
            </SignInButton>
          </div>
        )}

        {!setup && isSignedIn && state.kind !== 'error' && (
          <div className="flex items-center gap-2 text-muted-foreground" role="status">
            <LoaderCircle className="size-3.5 animate-spin" />
            <span>Checking which repositories you can connect</span>
          </div>
        )}
        {!isLoaded && <BlockSkeleton className="h-8 w-24" />}

        {importing && setup.repositories.length > 0 && (
          <GitHubImportForm
            error={state.kind === 'error' ? state.message : null}
            onImport={(input) => void finish(setup, 'The import could not start. Try again.', async () => {
              await actions.onImported(await actions.importRepository(input))
            })}
            pending={pending}
            setup={setup}
          />
        )}
        {connection && connection.repositories.length > 0 && (
          <RepositoryChoice
            onChoose={(selected) => setState({ kind: 'choosing', setup: connection, selected })}
            onConnect={(choice) => void finish(connection, 'Connecting failed. Try again.', async () => {
              await actions.connect(choice)
              await actions.onConnected(connection)
            })}
            pending={pending}
            selected={state.kind === 'choosing' ? state.selected : null}
            setup={connection}
          />
        )}

        {setup && (
          <InstallPrompt
            empty={setup.repositories.length === 0}
            onCheckAgain={() => authorize(githubSetupTarget(setup), setup)}
            onInstall={() => actions.rememberPendingTarget(githubSetupTarget(setup))}
            pending={pending}
            setup={setup}
          />
        )}
      </div>
    </>
  )
}

async function setupStateForStep(
  actions: SetupActions,
  step: ReturnType<typeof githubSetupStep>,
): Promise<SetupState> {
  if (step.kind === 'declined' || step.kind === 'incomplete') return { kind: step.kind }
  if (step.kind === 'resume') {
    try {
      await startAuthorization(actions, step.target)
      return { kind: 'pending', setup: null }
    } catch (error) {
      return { kind: 'error', message: resourceErrorMessage(error, 'GitHub could not be opened.'), setup: null }
    }
  }
  try {
    const setup = await actions.completeSetup({ code: step.code, state: step.state })
    const [onlyRepository, ...otherRepositories] = setup.repositories
    const selected = onlyRepository && otherRepositories.length === 0 ? onlyRepository.id : null
    return { kind: 'choosing', setup, selected }
  } catch (error) {
    return { kind: 'error', message: resourceErrorMessage(error, 'GitHub setup failed.'), setup: null }
  }
}

async function startAuthorization(actions: SetupActions, target: GitHubSetupTarget) {
  const { authorize_url } = await actions.startAuthorization(target)
  window.location.assign(authorize_url)
}

function RepositoryChoice({
  onChoose,
  onConnect,
  pending,
  selected,
  setup,
}: {
  onChoose: (id: number) => void
  onConnect: (choice: ConnectRepoGitHubInput) => void
  pending: boolean
  selected: number | null
  setup: GitHubConnectionSetup
}) {
  const [approvedPublicId, setApprovedPublicId] = useState<number | null>(null)
  const [runImportDraft, setRunImportDraft] = useState(String(setup.run_import_count))
  const runImportCount = parseRunImportCount(runImportDraft)
  const chosen = setup.repositories.find((repository) => repository.id === selected)
  const choice = githubConnectionInput(setup, chosen, approvedPublicId, runImportCount)
  return (
    <form
      className="space-y-5"
      onSubmit={(event) => {
        event.preventDefault()
        if (!pending && choice) onConnect(choice)
      }}
    >
      <fieldset className="min-w-0">
        <legend className="mb-2 text-base font-semibold tracking-tight">GitHub destination</legend>
        {setup.repositories.map((repository) => (
          <label className="flex min-h-11 cursor-pointer items-center gap-3 px-2 py-2 hover:bg-muted has-checked:bg-success-soft" key={repository.id}>
            <input
              checked={selected === repository.id}
              className="size-4 shrink-0 accent-success"
              disabled={pending}
              name="github-repository"
              onChange={() => {
                setApprovedPublicId(null)
                onChoose(repository.id)
              }}
              type="radio"
            />
            <span className="min-w-0 flex-1 font-mono text-[13px]">{repository.full_name}</span>
            <span className="text-[13px] text-muted-foreground">{repository.private ? 'Private' : 'Public'}</span>
          </label>
        ))}
      </fieldset>
      {chosen && (
        <div className="space-y-3 leading-5">
          {chosen.private ? (
            <p className="text-muted-foreground">
              People with access to {chosen.full_name} can read the changes and files Scope sends there,
              including files from restricted views.
            </p>
          ) : (
            <GitHubPublicSharingConsent
              approved={approvedPublicId === chosen.id}
              disabled={pending}
              fullName={chosen.full_name}
              onChange={(approved) => setApprovedPublicId(approved ? chosen.id : null)}
            />
          )}
          <p className="text-muted-foreground">Publishing <code>main</code> is off by default. It requires separate approval in settings.</p>
        </div>
      )}
      <div className="space-y-2 border-t border-border pt-5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <label className="font-medium leading-5" htmlFor="github-run-import-count">Recent runs to import</label>
          <Input
            aria-describedby="github-run-import-count-help"
            aria-invalid={runImportCount === null}
            className="h-8 w-24"
            disabled={pending}
            id="github-run-import-count"
            inputMode="numeric"
            max={1000}
            min={0}
            onChange={(event) => setRunImportDraft(event.target.value)}
            type="number"
            value={runImportDraft}
          />
        </div>
        <p
          className={runImportCount === null ? 'leading-5 text-danger-strong' : 'leading-5 text-muted-foreground'}
          id="github-run-import-count-help"
        >
          {runImportCount === null
            ? RUN_IMPORT_COUNT_HINT
            : 'Scope reads this many of GitHub’s most recent workflow runs for the Runs page. 0 imports none.'}
        </p>
      </div>
      <div className="flex flex-wrap gap-2">
        <Button
          disabled={pending || !choice}
          size="sm"
          type="submit"
        >
          {pending ? <LoaderCircle className="size-3.5 animate-spin" /> : <Plug className="size-3.5" />}
          <span>Connect repository</span>
        </Button>
        <Button asChild size="sm" variant="ghost">
          <Link params={{ owner: setup.owner_handle, repo: setup.repo_name }} search={{ section: 'github' }} to="/$owner/$repo/settings">
            Back to settings
          </Link>
        </Button>
      </div>
    </form>
  )
}

function InstallPrompt({
  empty,
  onCheckAgain,
  onInstall,
  pending,
  setup,
}: {
  empty: boolean
  onCheckAgain: () => void
  onInstall: () => void
  pending: boolean
  setup: GitHubSetupResponse
}) {
  return (
    <section className="space-y-3 border-t border-border pt-5">
      <p className="leading-5 text-muted-foreground">
        {empty
          ? 'Install Scope on the repository you want to use. Choose “Only select repositories” on GitHub. You need permission to push to it.'
          : "Don't see your repository? The app must be installed on it, and you need push access."}
      </p>
      <div className="flex flex-wrap gap-2">
        <Button asChild size="sm" variant={empty ? 'default' : 'secondary'}>
          <a href={setup.install_url} onClick={onInstall}>
            <ExternalLink className="size-3.5" />
            <span>Install the Scope GitHub App</span>
          </a>
        </Button>
        <Button disabled={pending} onClick={onCheckAgain} size="sm" type="button" variant="ghost">
          <RefreshCw className="size-3.5" />
          <span>Check again</span>
        </Button>
        {empty && connectsRepository(setup) && (
          <Button asChild size="sm" variant="ghost">
            <Link params={{ owner: setup.owner_handle, repo: setup.repo_name }} search={{ section: 'github' }} to="/$owner/$repo/settings">
              Back to settings
            </Link>
          </Button>
        )}
      </div>
    </section>
  )
}

function Closed({ description, title }: { description: string; title: string }) {
  return (
    <div className="col-span-full max-w-xl">
      <PageHeader description={description} title={title} />
      <div className="mt-6">
        <Button asChild variant="secondary">
          <Link to="/">Go to your repositories</Link>
        </Button>
      </div>
    </div>
  )
}
