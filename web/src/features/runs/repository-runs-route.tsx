import type { RepoGitHubWorkflowRunsInput, RepoParams } from '@/api/types'
import { PageErrorAlert } from '@/components/page-error-alert'
import { WorkbenchBar, WorkbenchBody, WorkbenchPane } from '@/components/page-header'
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
import { LoaderCircle, Plug, TerminalSquare } from 'lucide-react'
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
    (runId: string, signal: AbortSignal) =>
      loadRepoGitHubWorkflowRun({ data: { owner, repo: repoName, run_id: runId }, signal }),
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
    <WorkbenchPane>
      <WorkbenchBar title="Runs" />
      <WorkbenchBody>
        {value.kind === 'denied' ? (
          <PageErrorAlert title="Runs unavailable">
            Sign in as the owner or a repository member to view runs.
          </PageErrorAlert>
        ) : (
          <div className="pt-7">
            <RunsCiEmptyState github={github} params={params} />
          </div>
        )}
      </WorkbenchBody>
    </WorkbenchPane>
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
        description={offer.kind === 'connect' ? RUNS_COME_FROM_GITHUB
          : github.configured ? 'GitHub Actions runs will appear here when a workflow starts.'
            : 'GitHub Actions is unavailable on this server.'}
        icon={<TerminalSquare />}
        title="No runs yet"
      />
      {error && <PageErrorAlert title="GitHub could not be opened">{error}</PageErrorAlert>}
    </div>
  )
}

type RunsCiOffer =
  | { kind: 'none' }
  | { kind: 'connect'; canConnect: boolean }

const RUNS_COME_FROM_GITHUB = 'Runs come from this project’s GitHub Actions workflows once GitHub is connected.'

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
