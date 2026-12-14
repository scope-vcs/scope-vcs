import type { RepoGitHubWorkflowRunsInput, RepoParams } from '@/api/types'
import type {
  GitHubWorkflowRunDetailResponse,
  GitHubWorkflowRunListResponse,
  GitHubWorkflowNamesResponse,
  GitHubWorkflowRunsResponse,
} from '@/api/types.generated'
import { EmptyState } from '@/components/empty-state'
import { WorkbenchBar, WorkbenchBody, WorkbenchPane } from '@/components/page-header'
import { RelativeTimestamp } from '@/components/timestamp'
import { Button } from '@/components/ui/button'
import { Select } from '@/components/ui/select'
import { RunsSkeleton } from './runs-page-pending'
import { useCachedResource } from '@/lib/use-cached-resource'
import { cn } from '@/lib/utils'
import { Link, useLocation, useNavigate, useSearch } from '@tanstack/react-router'
import { ExternalLink, FlaskConical, LoaderCircle, TerminalSquare } from 'lucide-react'
import { useCallback, useMemo, useState } from 'react'
import { useRepoLayout, useRepoScope } from '../repo-detail/repo-layout-context'
import {
  type GitHubWorkflowRunRow,
  githubWorkflowFilterOptions,
  githubWorkflowRunRow,
  reloadGitHubWorkflowRunPages,
} from './github-workflow-run-model'
import { startGitHubWorkflowRunDetail } from './github-workflow-run-detail-resource'
import {
  githubWorkflowRunsIdentity,
  githubWorkflowRunsResource,
  loadMoreGitHubWorkflowRuns,
} from './github-workflow-runs-resource'
import { RunDuration } from './run-duration'
import { runStatus } from './run-status'
import { RunStatusIcon, RUN_TONE_TEXT_CLASS } from './run-status-icon'
import { githubWorkflowNamesResource } from './github-workflow-names-resource'
import { RUN_LINK_CLASS, RUN_REFERENCE_CLASS, RUN_REVISION_CLASS, RUN_ROW_CLASS, RUN_ROW_TIMESTAMP_CLASS } from './run-layout'
import { RunsRefreshAlert } from './runs-page-error'
import { startRunListTiming } from './run-log-timing'

export function GitHubWorkflowRunsPage({
  actionsUrl,
  initialRuns,
  initialNames,
  loadRuns,
  loadNames,
  loadRunDetail,
  params,
}: {
  actionsUrl?: string
  initialRuns?: GitHubWorkflowRunListResponse
  initialNames?: GitHubWorkflowNamesResponse
  loadRuns: (input: RepoGitHubWorkflowRunsInput, signal: AbortSignal) => Promise<GitHubWorkflowRunsResponse>
  loadNames: (input: RepoParams, signal: AbortSignal) => Promise<GitHubWorkflowNamesResponse>
  loadRunDetail: (runId: string, signal: AbortSignal) => Promise<GitHubWorkflowRunDetailResponse>
  params: RepoParams
}) {
  const { repo } = useRepoLayout()
  const scope = useRepoScope(repo)
  const navigate = useNavigate()
  const hash = useLocation({ select: (location) => location.hash })
  const workflow = useSearch({ from: '/$owner/$repo/runs' }).workflow ?? null
  const [loadingMore, setLoadingMore] = useState(false)
  const identity = scope ? githubWorkflowRunsIdentity(scope, workflow) : null
  const { owner, repo: repoName } = params
  const loadPage = useCallback(async (signal: AbortSignal, after?: string) => {
    const { github } = await loadRuns(
      { owner, repo: repoName, ...(workflow === null ? {} : { workflow }), ...(after ? { after } : {}) },
      signal,
    )
    if (!github) throw new Error('This repository no longer uses GitHub for CI. Reload to see its runs.')
    return github
  }, [loadRuns, owner, repoName, workflow])
  const load = (signal: AbortSignal) => reloadGitHubWorkflowRunPages(
    (identity ? githubWorkflowRunsResource.peek(identity)?.pages : undefined) ?? 1,
    (after) => loadPage(signal, after),
  )
  const initialValue = useMemo(
    () => (workflow === null && initialRuns ? { list: initialRuns, pages: 1 } : null),
    [initialRuns, workflow],
  )
  const resource = useCachedResource({
    fallbackError: 'Runs could not refresh.',
    identity,
    initialValue,
    load,
    resource: githubWorkflowRunsResource,
  })
  const runs = resource.value?.list ?? initialValue?.list ?? null
  const githubActionsUrl = runs?.actions_url ?? initialRuns?.actions_url ?? actionsUrl ?? null
  const rows = useMemo(() => runs?.workflow_runs.map(githubWorkflowRunRow) ?? [], [runs])
  const names = useCachedResource({
    fallbackError: 'Workflow names could not refresh.',
    identity: scope,
    initialValue: initialNames,
    load: useCallback((signal: AbortSignal) => loadNames({ owner, repo: repoName }, signal), [loadNames, owner, repoName]),
    resource: githubWorkflowNamesResource,
  })
  const workflows = githubWorkflowFilterOptions((names.value ?? initialNames)?.workflows ?? [], workflow)

  async function loadMore() {
    if (!identity) return
    setLoadingMore(true)
    try {
      await loadMoreGitHubWorkflowRuns(identity, (after, signal) => loadPage(signal, after))
    } finally {
      setLoadingMore(false)
    }
  }

  return (
    <WorkbenchPane>
      <WorkbenchBar
        actions={(
          <div className="flex min-w-0 flex-wrap items-center gap-x-4 gap-y-2 empty:hidden">
            {workflows.length > 0 || workflow !== null ? (
              <Select
                aria-label="Filter by workflow"
                className="max-w-40 sm:max-w-44"
                onChange={(event) => void navigate({
                  to: '/$owner/$repo/runs',
                  params,
                  replace: true,
                  resetScroll: false,
                  search: (current) => ({ ...current, workflow: event.target.value || undefined }),
                })}
                value={workflow ?? ''}
              >
                <option value="">All workflows</option>
                {workflows.map((name) => <option key={name} value={name}>{name}</option>)}
              </Select>
            ) : null}
            {githubActionsUrl ? (
              <a
                className="inline-flex min-h-8 items-center gap-1.5 text-sm text-muted-foreground hover:text-foreground"
                href={githubActionsUrl}
                rel="noopener noreferrer"
                target="_blank"
              >
                <span className="sr-only">All runs on </span>GitHub <ExternalLink aria-hidden="true" className="size-3.5" />
              </a>
            ) : null}
          </div>
        )}
        page
        title="Runs"
      />
      <WorkbenchBody>
        {resource.error ? (
          <RunsRefreshAlert error={resource.error} onRetry={resource.retry} title="Runs could not refresh" />
        ) : names.error ? (
          <RunsRefreshAlert error={names.error} onRetry={names.retry} title="Workflow filter could not refresh" />
        ) : null}
        <div className="pt-3">
          {!runs ? (
            resource.error ? null : <RunsSkeleton />
          ) : rows.length === 0 ? (
            workflow === null ? (
              <EmptyState
                action={repo.access.actor === 'Owner' ? (
                  <Button asChild size="sm" variant="secondary">
                    <Link hash="ci" params={params} to="/$owner/$repo/settings">
                      <FlaskConical className="size-3.5" />
                      <span>Test connection</span>
                    </Link>
                  </Button>
                ) : undefined}
                description="Runs appear here once GitHub Actions starts a workflow for this repository."
                icon={<TerminalSquare />}
                title="No runs yet"
              />
            ) : (
              <EmptyState
                description="GitHub has not reported a run of this workflow."
                icon={<TerminalSquare />}
                title={`No ${workflow} runs`}
              />
            )
          ) : (
            <>
              <ul>
                {rows.map((row, index) => <GitHubWorkflowRunItem
                  key={row.key}
                  params={params}
                  returning={hash === `run-${row.key}`}
                  row={row}
                  workflow={workflow}
                  onOpen={() => {
                    const run = runs.workflow_runs[index]
                    if (scope && run) {
                      startGitHubWorkflowRunDetail(scope, run, (signal) => loadRunDetail(String(run.id), signal))
                    }
                  }}
                />)}
              </ul>
              {runs.next_cursor ? (
                <div className="flex items-center justify-center gap-3 pt-5">
                  <Button
                    aria-busy={loadingMore}
                    disabled={loadingMore}
                    onClick={() => void loadMore()}
                    variant="secondary"
                  >
                    {loadingMore ? <LoaderCircle className="animate-spin" /> : null}
                    Load older runs
                  </Button>
                  <span className="text-xs text-muted-foreground">Showing {rows.length}</span>
                </div>
              ) : null}
            </>
          )}
        </div>
      </WorkbenchBody>
    </WorkbenchPane>
  )
}

function GitHubWorkflowRunItem({ params, returning, row, workflow, onOpen }: {
  params: RepoParams
  returning: boolean
  row: GitHubWorkflowRunRow
  workflow: string | null
  onOpen: () => void
}) {
  return (
    <li
      className={cn(
        RUN_ROW_CLASS,
        'relative -mx-2 scroll-my-3 rounded-md px-2 text-xs text-muted-foreground hover:bg-muted/60 focus-within:bg-muted/60',
        returning && 'bg-muted/60',
        row.state === 'running' && 'bg-info-soft/40',
      )}
      id={`run-${row.key}`}
    >
      <span aria-hidden="true" title={row.label}><RunStatusIcon state={row.state} /></span>
      <Link
        className={cn('min-w-0 text-sm font-medium text-foreground wrap-anywhere after:absolute after:inset-0', RUN_LINK_CLASS)}
        onClick={(event) => {
          startRunListTiming(event, row.key)
          onOpen()
        }}
        onFocus={onOpen}
        onPointerEnter={onOpen}
        params={{ ...params, runId: row.key }}
        search={{ workflow: workflow ?? undefined }}
        to="/$owner/$repo/runs/$runId"
      >
        {row.name}
        <span className={cn(
          'ml-2 text-xs font-medium',
          RUN_TONE_TEXT_CLASS[runStatus(row.state).tone],
          (row.label === 'failed' || row.label === 'succeeded') && 'sr-only',
        )}>{row.label}</span>
        <span className="sr-only"> {row.branch} {row.commit}</span>
      </Link>
      <span className={cn(RUN_REFERENCE_CLASS, 'font-mono wrap-anywhere', !row.branch && 'max-md:hidden')}>
        {row.requestId && row.branch ? (
          <Link
            className={cn(RUN_LINK_CLASS, 'relative underline decoration-muted-foreground/40')}
            params={{ ...params, requestId: row.requestId }}
            title="Open the request"
            to="/$owner/$repo/requests/$requestId"
          >
            {row.branch}
          </Link>
        ) : row.branch}
      </span>
      <span className={RUN_REVISION_CLASS}>
        <code>{row.commit}</code>
        <span className="min-w-0 wrap-anywhere">{row.event.replaceAll('_', ' ')}</span>
      </span>
      <span className="text-right tabular-nums">
        {row.startedAt !== null && (
          <>
            <span className="sr-only">Duration </span>
            <RunDuration end={row.completedAt} start={row.startedAt} />
          </>
        )}
      </span>
      <span className={cn(RUN_ROW_TIMESTAMP_CLASS, 'relative tabular-nums')}>
        <RelativeTimestamp value={row.at} />
      </span>
    </li>
  )
}
