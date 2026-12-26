import type { RunActionInput } from '@/api/types'
import type {
  GitHubWorkflowJobLogResponse,
  GitHubWorkflowRunDetailResponse,
  GitHubWorkflowRunResponse,
} from '@/api/types.generated'
import { WorkbenchPane } from '@/components/page-header'
import { RouteErrorContent } from '@/components/route-error-page'
import { SeparatedMetaItem } from '@/components/separated-meta'
import { RelativeTimestamp } from '@/components/timestamp'
import { ExternalLink } from 'lucide-react'
import { useCachedResource } from '@/lib/use-cached-resource'
import { Link } from '@tanstack/react-router'
import { useMemo, useState, useLayoutEffect, useRef } from 'react'
import { useRepoLayout, useRepoScope } from '../repo-detail/repo-layout-context'
import { githubRunResult } from './github-run-status'
import { GitHubWorkflowJobPane } from './github-workflow-job-pane'
import {
  githubJobKey,
  githubRunCanChange,
  githubRunEnd,
  githubSettledResult,
} from './github-workflow-run-detail-model'
import {
  githubWorkflowRunDetailIdentity,
  githubWorkflowRunDetailResource,
  loadingRunDetail,
  type GitHubWorkflowRunDetailLoad,
  useGitHubWorkflowRunRecheck,
} from './github-workflow-run-detail-resource'
import { RunDuration } from './run-duration'
import { startRunJobTiming, useRunLogAbsence, useRunLogTimingPage } from './run-log-timing'
import { runJobLinkForHash, runJobPanelId, type RunJobLink } from './run-job-ids'
import { RunJobTree } from './run-job-tree'
import { RUN_PANE_CLASS, RUN_BODY_CLASS } from './run-layout'
import { runDurationLead } from './run-status'
import { RunDetailPagePending } from './run-detail-pending'
import { RunHeaderStatus, RunPageHeader } from './run-detail-header'

type GitHubWorkflowRunDetailPageProps = {
  loadDetail: GitHubWorkflowRunDetailLoad
  loadLog: (jobId: string, signal: AbortSignal) => Promise<GitHubWorkflowJobLogResponse>
  params: RunActionInput
}

export function GitHubWorkflowRunDetailPage({
  loadDetail,
  loadLog,
  params,
}: GitHubWorkflowRunDetailPageProps) {
  const { repo } = useRepoLayout()
  useRunLogTimingPage(params.run_id)
  const scope = useRepoScope(repo)
  const identity = scope ? githubWorkflowRunDetailIdentity(scope, params.run_id) : null
  const load = useMemo(() => loadingRunDetail(identity, loadDetail), [identity, loadDetail])
  const resource = useCachedResource({
    fallbackError: 'The run could not refresh.',
    identity,
    load,
    resource: githubWorkflowRunDetailResource,
  })
  if (!resource.value) {
    return resource.error ? <RunDetailPageError error={resource.error} /> : <RunDetailPagePending />
  }
  return (
    <GitHubWorkflowRunView
      detail={resource.value}
      error={resource.error}
      identity={identity}
      loadLog={loadLog}
      onRetry={resource.retry}
      params={params}
      scope={scope}
    />
  )
}

function GitHubWorkflowRunView({
  detail,
  error,
  identity,
  loadLog,
  onRetry,
  params,
  scope,
}: {
  detail: GitHubWorkflowRunDetailResponse
  error: string | null
  identity: string | null
  loadLog: GitHubWorkflowRunDetailPageProps['loadLog']
  onRetry: () => void
  params: RunActionInput
  scope: string | null
}) {
  useGitHubWorkflowRunRecheck(identity, githubRunCanChange(detail))

  const [chosenKey, setChosenKey] = useState<string | null>(null)
  const [link, setLink] = useState<RunJobLink | null>(null)
  useRunJobHash((hash) => {
    const linked = runJobLinkForHash(detail.jobs.map(githubJobKey), hash)
    if (linked === null) return null
    setChosenKey(linked.key)
    setLink(linked)
    return linked.key
  })
  const selectedJob = detail.jobs.find((job) => githubJobKey(job) === chosenKey)
    ?? detail.jobs.find((job) => job.id === detail.opening_job_id)
    ?? detail.jobs[0] ?? null
  useRunLogAbsence(params.run_id, selectedJob === null && !detail.jobs_not_read_yet)
  const runEnd = githubRunEnd(detail.run)
  const summaries = useMemo(() => detail.jobs.map((job) => {
    const { state, completedAt } = githubSettledResult(job, runEnd)
    return { key: githubJobKey(job), name: job.name, state, startedAt: job.started_at_unix, completedAt }
  }), [detail.jobs, runEnd])

  const multiple = summaries.length > 1
  const failure = summaries.find((job) => job.state === 'failed')

  function pickJob(key: string) {
    const job = detail.jobs.find((listed) => githubJobKey(listed) === key)
    if (!job) return
    if (job !== selectedJob) startRunJobTiming(params.run_id)
    setChosenKey(key)
    window.history.replaceState(window.history.state, '', `#${runJobPanelId(key)}`)
  }

  return (
    <WorkbenchPane className={RUN_PANE_CLASS}>
      <GitHubWorkflowRunHeader
        error={error}
        jobStates={summaries.map((job) => job.state)}
        onFailure={failure && failure.key !== String(selectedJob?.id) ? () => pickJob(failure.key) : undefined}
        onRetry={onRetry}
        params={params}
        run={detail.run}
      />
      {detail.jobs.length === 0 ? (
        <p aria-busy={detail.jobs_not_read_yet} className="py-6 text-sm text-muted-foreground">
          {detail.jobs_not_read_yet ? 'Loading jobs…' : 'Jobs appear here once the run starts.'}
        </p>
      ) : (
        <div className={multiple ? RUN_BODY_CLASS : 'flex min-h-0 flex-1 flex-col'}>
          {multiple && (
            <RunJobTree jobs={summaries} onSelect={pickJob} selectedKey={selectedJob ? githubJobKey(selectedJob) : null} />
          )}
          {selectedJob ? (
            <div
              className="flex min-w-0 flex-1 flex-col lg:min-h-0"
              id={runJobPanelId(githubJobKey(selectedJob))}
            >
              <GitHubWorkflowJobPane
                includedLog={selectedJob.id === detail.opening_job_id ? detail.opening_job_log : null}
                job={selectedJob}
                key={githubJobKey(selectedJob)}
                link={link?.key === githubJobKey(selectedJob) ? link : null}
                loadLog={loadLog}
                multiple={multiple}
                runEnd={runEnd}
                runId={params.run_id}
                scope={scope}
              />
            </div>
          ) : null}
        </div>
      )}
    </WorkbenchPane>
  )
}

function GitHubWorkflowRunHeader({
  error,
  jobStates,
  onFailure,
  onRetry,
  params,
  run,
}: {
  error: string | null
  jobStates: readonly string[]
  onFailure: (() => void) | undefined
  onRetry: () => void
  params: RunActionInput
  run: GitHubWorkflowRunResponse
}) {
  const result = githubRunResult(run.status, run.conclusion)
  const started = run.run_started_at_unix

  return (
    <RunPageHeader
      action={(
        <a
          className="inline-flex shrink-0 items-center gap-1.5 hover:text-foreground pointer-coarse:min-h-11 max-sm:size-11 max-sm:justify-center"
          href={run.html_url}
          rel="noopener noreferrer"
          target="_blank"
          title="Open on GitHub"
        >
          <span className="max-sm:sr-only">Open on GitHub</span>
          <ExternalLink aria-hidden="true" className="size-3.5 max-sm:size-4" />
        </a>
      )}
      error={error}
      jobStates={jobStates}
      name={run.workflow_name}
      onFailure={onFailure}
      onRetry={onRetry}
      runId={params.run_id}
    >
      <SeparatedMetaItem>
        <RunHeaderStatus state={result.state}>
          {started === null ? (
            <span className="first-letter:uppercase">{result.label}</span>
          ) : (
            <>
              {runDurationLead(result.state, result.label)}{' '}
              <RunDuration end={githubRunEnd(run)} start={started} />
            </>
          )}
        </RunHeaderStatus>
      </SeparatedMetaItem>
      {run.branch ? (
        <SeparatedMetaItem className="[&>span]:whitespace-normal [&>span]:wrap-anywhere">
          {run.request_id ? (
            <Link
              className="underline underline-offset-2 hover:text-foreground"
              params={{ owner: params.owner, repo: params.repo, requestId: run.request_id }}
              title="Open the request"
              to="/$owner/$repo/requests/$requestId"
            >
              {run.branch}
            </Link>
          ) : run.branch}
        </SeparatedMetaItem>
      ) : null}
      <SeparatedMetaItem>
        <code>{run.head_oid.slice(0, 7)}</code>
      </SeparatedMetaItem>
      <SeparatedMetaItem>{run.event.replaceAll('_', ' ')}</SeparatedMetaItem>
      {started === null ? null : (
        <SeparatedMetaItem>
          started <RelativeTimestamp value={started} />
        </SeparatedMetaItem>
      )}
    </RunPageHeader>
  )
}

export function RunDetailPageError({ error }: { error: unknown }) {
  return (
    <WorkbenchPane>
      <RouteErrorContent
        error={error}
        fallbackMessage="Unexpected run detail error"
        title="Run unavailable"
      />
    </WorkbenchPane>
  )
}

function useRunJobHash(select: (hash: string) => string | null) {
  const selectRef = useRef(select)
  useLayoutEffect(() => {
    selectRef.current = select
  })
  useLayoutEffect(() => {
    let frame = 0
    const onHash = () => {
      const key = selectRef.current(window.location.hash)
      if (key === null) return
      cancelAnimationFrame(frame)
      frame = requestAnimationFrame(() => {
        document
          .querySelector(`button[aria-controls="${CSS.escape(runJobPanelId(key))}"]`)
          ?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
      })
    }
    onHash()
    window.addEventListener('hashchange', onHash)
    return () => {
      cancelAnimationFrame(frame)
      window.removeEventListener('hashchange', onHash)
    }
  }, [])
}
