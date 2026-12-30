import type { RepoGitHubWorkflowRunsInput, RepoParams } from '@/api/types'
import type {
  GitHubWorkflowRunDetailResponse,
  GitHubWorkflowRunListResponse,
  GitHubWorkflowNamesResponse,
  GitHubWorkflowRunsResponse,
} from '@/api/types.generated'
import { EmptyState } from '@/components/empty-state'
import { RelativeTimestamp } from '@/components/timestamp'
import { Button } from '@/components/ui/button'
import { Select } from '@/components/ui/select'
import { RunsSkeleton } from './runs-page-pending'
import { useCachedResource } from '@/lib/use-cached-resource'
import { useHydrated } from '@/lib/use-hydrated'
import { cn } from '@/lib/utils'
import { Link, useLocation, useNavigate, useSearch } from '@tanstack/react-router'
import { ArrowRight, ExternalLink, FlaskConical, LoaderCircle, TerminalSquare } from 'lucide-react'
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
import {
  RUN_DURATION_CLASS,
  RUN_EVENT_CLASS,
  RUN_LINK_CLASS,
  RUN_REFERENCE_CLASS,
  RUN_ROW_CLASS,
  RUN_TIMESTAMP_CLASS,
  RunsLayout,
  RunsList,
} from './run-layout'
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
  loadRunDetail: (runId: string, heldLogJobId: string | null, signal: AbortSignal) => Promise<GitHubWorkflowRunDetailResponse>
  params: RepoParams
}) {
  const { repo } = useRepoLayout()
  const scope = useRepoScope(repo)
  const navigate = useNavigate()
  const hydrated = useHydrated()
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
  const failureIndex = rows.findIndex((row) => row.state === 'failed')
  const failure = rows[failureIndex]

  function prepareRun(index: number) {
    const run = runs?.workflow_runs[index]
    if (scope && run) {
      startGitHubWorkflowRunDetail(scope, run, (heldLogJobId, signal) => loadRunDetail(String(run.id), heldLogJobId, signal))
    }
  }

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
    <RunsLayout
      failure={failure && (
        <Link
          className="inline-flex min-h-8 items-center gap-1.5 text-[13px] font-medium text-danger-strong underline-offset-4 hover:underline"
          onClick={(event) => {
            startRunListTiming(event, failure.key)
            prepareRun(failureIndex)
          }}
          params={{ ...params, runId: failure.key }}
          search={{ workflow: workflow ?? undefined }}
          title={`${failure.name} · ${failure.commit}`}
          to="/$owner/$repo/runs/$runId"
        >
          Latest failure <ArrowRight aria-hidden="true" className="size-3.5" />
        </Link>
      )}
      actions={(
        <>
          {workflows.length > 0 || workflow !== null ? (
            <Select
              aria-label="Filter by workflow"
              className="max-w-full max-sm:flex-1 sm:max-w-64"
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
              className="inline-flex min-h-8 items-center gap-1.5 text-[13px] text-muted-foreground hover:text-foreground"
              href={githubActionsUrl}
              rel="noopener noreferrer"
              target="_blank"
            >
              <span className="sr-only">All runs on </span>GitHub <ExternalLink aria-hidden="true" className="size-3.5" />
            </a>
          ) : null}
        </>
      )}
    >
      {resource.error ? (
        <RunsRefreshAlert error={resource.error} onRetry={resource.retry} title="Runs could not refresh" />
      ) : names.error ? (
        <RunsRefreshAlert error={names.error} onRetry={names.retry} title="Workflow filter could not refresh" />
      ) : null}
      {!runs ? (
        resource.error ? null : <RunsSkeleton />
      ) : rows.length === 0 ? (
        workflow === null ? (
          <EmptyState
            className="items-start p-0 text-left"
            action={repo.access.actor === 'Owner' ? (
              <Button asChild size="sm" variant="secondary">
                <Link params={params} search={{ section: 'github' }} to="/$owner/$repo/settings">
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
            className="items-start p-0 text-left"
            description="GitHub has not reported a run of this workflow."
            icon={<TerminalSquare />}
            title={`No ${workflow} runs`}
          />
        )
      ) : (
        <>
          <RunsList>
            {rows.map((row, index) => <GitHubWorkflowRunItem
              key={row.key}
              params={params}
              returning={hydrated && hash === `run-${row.key}`}
              row={row}
              workflow={workflow}
              onOpen={() => prepareRun(index)}
            />)}
          </RunsList>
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
    </RunsLayout>
  )
}

function revealReturningRunOnMount(row: HTMLLIElement | null) {
  row?.scrollIntoView({ block: 'center' })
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
        'relative -mx-2 scroll-my-3 rounded-sm px-2 hover:bg-muted/60 focus-within:bg-muted/60',
        returning && 'bg-muted/60',
      )}
      id={`run-${row.key}`}
      ref={returning ? revealReturningRunOnMount : undefined}
    >
      <Link
        className={cn('flex min-w-0 items-baseline gap-2.5 text-sm font-medium text-foreground wrap-anywhere after:absolute after:inset-0', RUN_LINK_CLASS)}
        onClick={(event) => {
          startRunListTiming(event, row.key)
          onOpen()
        }}
        params={{ ...params, runId: row.key }}
        search={{ workflow: workflow ?? undefined }}
        to="/$owner/$repo/runs/$runId"
      >
        <span aria-hidden="true" className="self-start pt-0.5" title={row.label}><RunStatusIcon state={row.state} /></span>
        <span>
          {row.name}{' '}
          <span className={cn(
            'text-xs whitespace-nowrap',
            RUN_TONE_TEXT_CLASS[runStatus(row.state).tone],
            (row.label === 'failed' || row.label === 'succeeded') && 'sr-only',
          )}>{row.label}</span>
          <span className="sr-only"> {row.branch} {row.commit}</span>
        </span>
      </Link>
      <span className={RUN_REFERENCE_CLASS}>
        <code className="shrink-0">{row.commit}</code>
        {row.requestId && row.branch ? (
          <Link
            className={cn(RUN_LINK_CLASS, 'relative underline decoration-muted-foreground/40')}
            params={{ ...params, requestId: row.requestId }}
            preload={false}
            title="Open the request"
            to="/$owner/$repo/requests/$requestId"
          >
            {row.branch}
          </Link>
        ) : row.branch && <span>{row.branch}</span>}
      </span>
      <span className={RUN_EVENT_CLASS}>{row.event.replaceAll('_', ' ')}</span>
      <span className={RUN_DURATION_CLASS}>
        {row.startedAt !== null && (
          <>
            <span className="sr-only">Duration </span>
            <RunDuration end={row.completedAt} start={row.startedAt} />
          </>
        )}
      </span>
      <span className={cn('relative', RUN_TIMESTAMP_CLASS)}>
        <RelativeTimestamp value={row.at} />
      </span>
    </li>
  )
}
