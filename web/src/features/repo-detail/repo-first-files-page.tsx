import type { ReadableRepoSummary, RepoParams } from '@/api/types'
import type { GitHubConnectionResponse } from '@/api/types.generated'
import { CopyableCodeBlock } from '@/components/copyable-code-block'
import { PageContent } from '@/components/page-header'
import { PageErrorAlert } from '@/components/page-error-alert'
import { Button } from '@/components/ui/button'
import { TextSkeleton } from '@/components/ui/skeleton'
import { useCachedResource, useRetryOnReconnect } from '@/lib/use-cached-resource'
import { ExternalLink, LoaderCircle, RefreshCw } from 'lucide-react'
import { useCallback } from 'react'
import { ImportZones } from '@/features/onboarding/import-zones'
import type { Assignments } from '@/features/onboarding/sharing'
import { useRepoScope } from './repo-layout-context'
import { repoSettingsResource, retainGitHubConnection, type RepoSettingsData } from './repo-settings-resource'
import { useSettingsAction } from './use-settings-action'

export type RepoImportActions = {
  draft?: { paths: Assignments; onChange: (paths: Assignments) => void }
  loadSettings: (params: RepoParams, signal: AbortSignal) => Promise<RepoSettingsData>
  retryImport: (params: RepoParams, trustTools?: boolean) => Promise<GitHubConnectionResponse>
}

export function RepoFirstFilesPage({ actions, params, repo }: {
  actions: RepoImportActions
  params: RepoParams
  repo: ReadableRepoSummary
}) {
  if (repo.access.actor !== 'Owner') {
    return (
      <PageContent>
        <h1 className="page-title">Waiting for the first push</h1>
        <p className="mt-3 text-sm text-muted-foreground">The owner hasn’t published any files yet.</p>
      </PageContent>
    )
  }
  return <OwnerFirstFiles actions={actions} params={params} repo={repo} />
}

function OwnerFirstFiles({ actions, params, repo }: {
  actions: RepoImportActions
  params: RepoParams
  repo: ReadableRepoSummary
}) {
  const scope = useRepoScope(repo)
  const { owner, repo: name } = params
  const { loadSettings } = actions
  const settings = useCachedResource({
    fallbackError: 'The import status could not be loaded.',
    identity: scope,
    load: useCallback((signal: AbortSignal) => loadSettings({ owner, repo: name }, signal), [loadSettings, owner, name]),
    resource: repoSettingsResource,
  })
  useRetryOnReconnect(settings)
  const { act, errorAlert, pending } = useSettingsAction<'retry'>()
  const github = settings.value?.github
  const connection = github?.connection
  const sync = connection?.main_sync

  if (!github) {
    return (
      <PageContent>
        {settings.error || settings.value ? (
          <div className="max-w-[62ch] space-y-4">
            <PageErrorAlert className="mt-0" title="Setup status unavailable">
              {settings.error ?? 'Scope could not read this repository’s GitHub connection.'}
            </PageErrorAlert>
            <Button onClick={settings.retry} type="button" variant="secondary"><RefreshCw />Try again</Button>
          </div>
        ) : <TextSkeleton length="long" />}
      </PageContent>
    )
  }
  if (!connection || !sync) {
    return (
      <PageContent>
        <h1 className="page-title">Waiting for the first push</h1>
        <div className="mt-4 space-y-4 text-sm">
          <p>Commit your changes and keep the default visibility rules for the first push.</p>
          <CopyableCodeBlock copyLabel="Copy visibility command" value="scope visibility show" />
          <CopyableCodeBlock copyLabel="Copy first push command" value="scope push --main" />
        </div>
      </PageContent>
    )
  }

  const source = (
    <a
      className="mt-3 inline-flex items-center gap-1.5 font-mono text-[13px] text-muted-foreground [overflow-wrap:anywhere] hover:text-foreground hover:underline"
      href={connection.github_url}
      rel="noreferrer"
      target="_blank"
    >
      {connection.github_full_name} <ExternalLink aria-hidden className="size-3.5 shrink-0" />
    </a>
  )
  if (sync.state === 'failed') {
    return (
      <PageContent>
        <h1 className="page-title">Import stopped</h1>
        {source}
        <div className="mt-6 max-w-[62ch] space-y-4 text-sm">
          <PageErrorAlert className="mt-0" title="Nothing was imported">{sync.error}</PageErrorAlert>
          <Button
            disabled={pending !== null}
            onClick={() => void act('retry', 'The import could not start', async () => {
              const github = await actions.retryImport({ owner, repo: name }, sync.agent_tools_blocked ?? undefined)
              if (scope) retainGitHubConnection(scope, github)
            })}
            type="button"
          >
            {pending ? <LoaderCircle className="animate-spin" /> : <RefreshCw />}
            {sync.agent_tools_blocked ? 'Trust scripts, verify links and retry' : 'Try again'}
          </Button>
          {errorAlert}
        </div>
      </PageContent>
    )
  }
  if (actions.draft && sync.import_paths?.length && (sync.state === 'queued' || sync.state === 'running')) {
    return (
      <PageContent>
        <ImportZones roots={sync.import_paths} {...actions.draft} />
      </PageContent>
    )
  }
  return (
    <PageContent>
      <div role="status">
        <h1 className="page-title flex items-center gap-3">
          <LoaderCircle aria-hidden className="size-5 shrink-0 animate-spin text-muted-foreground" />
          Importing from GitHub
        </h1>
        {source}
        <p className="mt-4 text-sm text-muted-foreground">You can leave this page. When the import finishes, set up views from your repositories.</p>
        {sync.error && <p className="mt-4 max-w-[62ch] text-sm">{sync.error} Trying again.</p>}
      </div>
    </PageContent>
  )
}
