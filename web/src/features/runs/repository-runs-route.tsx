import type { RepoGitHubWorkflowRunsInput, RepoParams } from '@/api/types'
import { PageErrorAlert } from '@/components/page-error-alert'
import { Link, useLocation } from '@tanstack/react-router'
import { RunsLayout } from './run-layout'
import { useCachedResource, resourceErrorMessage } from '@/lib/use-cached-resource'
import { GitHubWorkflowRunsPage } from '@/features/runs/github-workflow-runs'
import {
  loadRepoGitHubWorkflowRun,
  loadRepoGitHubWorkflowRuns,
  loadRepoGitHubWorkflowNames,
  loadRepoRunPage,
} from '@/routes/-run-history-actions'
import { loadRepoSettingsData, startRepoGitHubAuthorization } from '@/routes/-repo-settings-actions'
import { useAuth } from '@clerk/tanstack-react-start'
import { useCallback, useMemo, useState } from 'react'
import { useRepoLayout, useRepoScope } from '../repo-detail/repo-layout-context'
import { repoResourceScope } from '../repo-detail/repo-resource-scope'
import { RunsPageError } from './runs-page-error'
import { RunsPagePending } from './runs-page-pending'
import { runsPageResource, seedGitHubWorkflowRuns } from './runs-page-resource'
import type { GitHubAuthorizeResponse, GitHubConnectionResponse } from '@/api/types.generated'
import { EmptyState } from '@/components/empty-state'
import { Button } from '@/components/ui/button'
import { LoaderCircle, Plug } from 'lucide-react'
import { openGitHubAuthorization } from '../github/github-authorization'
import { type RepoSettingsData, repoSettingsResource } from '../repo-detail/repo-settings-resource'

export function RepositoryRunsRoute({ params }: { params: RepoParams }) {
  const { repo } = useRepoLayout()
  const scope = useRepoScope(repo)
  const { owner, repo: repoName } = params
  const page = useCachedResource({
    fallbackError: 'Runs are unavailable.',
    identity: scope,
    load: useCallback(async (signal: AbortSignal) => {
      const loaded = await loadRepoRunPage({ data: { owner, repo: repoName }, signal })
      if (!signal.aborted && scope && loaded.kind === 'github') {
        seedGitHubWorkflowRuns(scope, loaded.github, loaded.names)
      }
      return loaded
    }, [owner, repoName, scope]),
    resource: runsPageResource,
  })
  const loadRuns = useCallback(
    (data: RepoGitHubWorkflowRunsInput, signal: AbortSignal) => loadRepoGitHubWorkflowRuns({ data, signal }),
    [],
  )
  const loadNames = useCallback(
    (data: RepoParams, signal: AbortSignal) => loadRepoGitHubWorkflowNames({ data, signal }),
    [],
  )
  const loadRunDetail = useCallback(
    (runId: string, heldLogJobId: string | null, signal: AbortSignal) =>
      loadRepoGitHubWorkflowRun({ data: { owner, repo: repoName, run_id: runId, held_log_job_id: heldLogJobId }, signal }),
    [owner, repoName],
  )
  const value = page.value
  const github = useMemo(() => ({
    configured: value?.kind === 'not-connected' && value.configured,
    loadSettings: loadRepoSettingsData,
    startAuthorization: startRepoGitHubAuthorization,
  }), [value])

  if (!value) return page.error ? <RunsPageError error={page.error} /> : <RunsPagePending />

  if (value.kind === 'github') {
    return (
      <GitHubWorkflowRunsPage
        actionsUrl={value.github.actions_url}
        key={`${owner}/${repoName}`}
        loadNames={loadNames}
        loadRunDetail={loadRunDetail}
        loadRuns={loadRuns}
        params={params}
      />
    )
  }

  return (
    <RunsLayout>
      {value.kind === 'denied' ? <RunsAccessNotice params={params} /> : <RunsCiEmptyState github={github} params={params} />}
    </RunsLayout>
  )
}

function RunsAccessNotice({ params }: { params: RepoParams }) {
  const { isSignedIn } = useAuth()
  const href = useLocation({ select: (location) => location.href })
  return (
    <div className="space-y-4 text-sm">
      <p className="text-muted-foreground">Run history is available to repository members who can read every file.</p>
      <Button asChild size="sm" variant="secondary">
        {isSignedIn
          ? <Link params={params} to="/$owner/$repo">Back to repository</Link>
          : <Link params={{ _splat: '' }} search={{ redirect_url: href }} to="/sign-in/$">Sign in and return</Link>}
      </Button>
    </div>
  )
}

type RunsGitHubActions = {
  configured: boolean
  loadSettings: (params: RepoParams, signal: AbortSignal) => Promise<RepoSettingsData>
  startAuthorization: (params: RepoParams) => Promise<GitHubAuthorizeResponse>
}

function RunsCiEmptyState({
  github,
  params,
}: {
  github: RunsGitHubActions
  params: RepoParams
}) {
  const { isLoaded, userId } = useAuth()
  const { repo } = useRepoLayout()
  const maintainer = repo.access.actor !== 'Public'
  const scope = isLoaded && maintainer && github.configured ? repoResourceScope(repo, userId ?? null) : null
  const { loadSettings, startAuthorization } = github
  const { owner, repo: repoName } = params
  const settings = useCachedResource({
    fallbackError: 'Repository settings could not be loaded.',
    identity: scope,
    load: useCallback(
      (signal: AbortSignal) => loadSettings({ owner, repo: repoName }, signal),
      [loadSettings, owner, repoName],
    ),
    resource: repoSettingsResource,
  })
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const offer = runsCiOffer({
    configured: github.configured,
    github: settings.value?.github ?? null,
    maintainer,
  })

  async function connect() {
    setError(null)
    setPending(true)
    try {
      await openGitHubAuthorization(() => startAuthorization({ owner, repo: repoName }))
    } catch (cause) {
      setPending(false)
      setError(resourceErrorMessage(cause, 'Try again.'))
    }
  }

  return (
    <div>
      <EmptyState
        action={offer.kind === 'connect' && offer.canConnect ? (
          <Button disabled={pending} onClick={() => void connect()} size="sm" type="button">
            {pending ? <LoaderCircle className="size-3.5 animate-spin" /> : <Plug className="size-3.5" />}
            <span>Connect GitHub</span>
          </Button>
        ) : undefined}
        className="items-start p-0 text-left"
        title={offer.kind === 'connect' ? 'GitHub Actions isn’t connected'
          : github.configured ? 'No workflow runs yet' : 'GitHub Actions is unavailable on this server'}
      />
      {error && <PageErrorAlert title="GitHub could not be opened">{error}</PageErrorAlert>}
    </div>
  )
}

type RunsCiOffer =
  | { kind: 'none' }
  | { kind: 'connect'; canConnect: boolean }

function runsCiOffer({
  configured,
  github,
  maintainer,
}: {
  configured: boolean
  github: GitHubConnectionResponse | null
  maintainer: boolean
}): RunsCiOffer {
  if (!configured) return { kind: 'none' }
  if (!maintainer || !github) return { kind: 'connect', canConnect: false }
  if (!github.configured || github.connection) return { kind: 'none' }
  return { kind: 'connect', canConnect: true }
}
