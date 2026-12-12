import type { GitHubWorkflowJobLogResponse, GitHubWorkflowJobResponse } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { useCachedResource, useRetryOnReconnect } from '@/lib/use-cached-resource'
import { useCallback, useMemo, useState, type ReactNode } from 'react'
import {
  githubJobFailedStep,
  githubJobKey,
  githubJobLog,
  githubJobLogAbsence,
  githubOpeningStep,
  githubSettledResult,
} from './github-workflow-run-detail-model'
import {
  githubWorkflowJobLogIdentity,
  githubWorkflowJobLogResource,
} from './github-workflow-run-detail-resource'
import { RunDuration } from './run-duration'
import { runJobPanelId, runLogLineId, type RunJobLink } from './run-job-ids'
import { lineByAnchor, lineByNumber, logLinesText, type LogLine } from './run-log-lines'
import { RunLogPlaceholder, RunLogText, type RunLogFocus } from './run-log-text'
import { observeRunLogFetching, useRunLogPaintTiming } from './run-log-timing'
import { RunLogTools, useRunLogSearch } from './run-log-tools'
import { runJobShortName } from './run-job-tree-model'
import { RunStatusIcon } from './run-status-icon'
import { cn } from '@/lib/utils'
import { ChevronRight } from 'lucide-react'

const LINK_CLASS = 'underline underline-offset-2 hover:text-foreground'
const NO_LINES: readonly LogLine[] = []
const NO_STEPS: ReadonlySet<number> = new Set()

type FocusRequest = { kind: 'anchor'; anchor: string } | { kind: 'first-error' } | null

export function GitHubWorkflowJobPane({
  includedLog,
  job,
  link,
  loadLog,
  runEnd,
  runId,
  scope,
}: {
  includedLog: GitHubWorkflowJobLogResponse | null
  job: GitHubWorkflowJobResponse
  link: RunJobLink | null
  loadLog: (jobId: string, signal: AbortSignal) => Promise<GitHubWorkflowJobLogResponse>
  runEnd: number | null
  runId: string
  scope: string | null
}) {
  const key = githubJobKey(job)
  const finished = job.status === 'completed'
  const load = useCallback(async (signal: AbortSignal) => {
    const answer = await loadLog(key, signal)
    if (answer.state === 'pending' || (answer.state === 'kept' && answer.fetched)) observeRunLogFetching(runId)
    return answer
  }, [key, loadLog, runId])
  const log = useCachedResource({
    fallbackError: 'The log could not load.',
    identity: scope && finished ? githubWorkflowJobLogIdentity(scope, runId, key) : null,
    initialValue: includedLog,
    load,
    resource: githubWorkflowJobLogResource,
  })
  useRetryOnReconnect(log)
  const [wrap, setWrap] = useState(true)
  const [times, setTimes] = useState(false)
  const result = githubSettledResult(job, runEnd)
  const failedStep = githubJobFailedStep(job)
  const logText = log.value?.state === 'kept' ? log.value.text : null
  const parsed = useMemo(() => logText === null ? null : githubJobLog(logText, job.steps), [job.steps, logText])
  const search = useRunLogSearch(parsed?.lines ?? NO_LINES)

  const [seenLink, setSeenLink] = useState(link)
  const [openSteps, setOpenSteps] = useState<ReadonlySet<number> | null>(() => openingSteps(job, link))
  const [markedAnchor, setMarkedAnchor] = useState(link?.line ?? null)
  const [focusRequest, setFocusRequest] = useState<FocusRequest>(
    anchorFocus(link) ?? (failedStep ? { kind: 'first-error' } : null),
  )
  if (link !== seenLink) {
    setSeenLink(link)
    const linkedStep = link?.step ?? null
    if (linkedStep !== null) setOpenSteps((current) => new Set([...current ?? [], linkedStep]))
    setMarkedAnchor(link?.line ?? null)
    setFocusRequest(anchorFocus(link))
  }
  if (openSteps === null) {
    const opening = githubOpeningStep(job)
    if (opening !== null) {
      setOpenSteps(new Set([opening]))
      if (failedStep && focusRequest === null) setFocusRequest({ kind: 'first-error' })
    }
  }
  if (search.query && focusRequest !== null) setFocusRequest(null)

  const markedLine = useMemo(
    () => (parsed ? lineByAnchor(parsed.lines, markedAnchor)?.number ?? null : null),
    [markedAnchor, parsed],
  )
  const focus = useMemo<RunLogFocus | null>(() => {
    if (!parsed || focusRequest === null) return null
    if (focusRequest.kind === 'anchor') {
      const line = lineByAnchor(parsed.lines, focusRequest.anchor)
      return line ? { line: line.number } : null
    }
    const failedLines = failedStep ? parsed.stepLines.get(failedStep.number) ?? [] : []
    const firstError = failedLines.find((line) => line.kind === 'error')
    return firstError ? { line: firstError.number } : null
  }, [failedStep, focusRequest, parsed])
  const activeFocus = search.focus ?? focus
  const matchStep = search.current && parsed ? lineByNumber(parsed.lines, search.current.line)?.step ?? null : null
  const openedSteps = openSteps ?? NO_STEPS
  const shownSteps = matchStep === null || openedSteps.has(matchStep) ? openedSteps : new Set([...openedSteps, matchStep])
  const shownKey = [...shownSteps].sort((left, right) => left - right).join(',')
  const visibleText = useMemo(() => {
    if (!parsed) return ''
    if (job.steps.length === 0) return logLinesText(parsed.lines)
    const shown = new Set(shownKey.split(',').map(Number))
    return job.steps.filter((step) => shown.has(step.number)).map((step) => logLinesText(parsed.stepLines.get(step.number) ?? NO_LINES)).join('\n')
  }, [job.steps, parsed, shownKey])
  const copyText = useMemo(() => (parsed ? logLinesText(parsed.lines) : ''), [parsed])
  useRunLogPaintTiming({
    runId,
    settled: !finished || (log.value ? log.value.state !== 'pending' : log.error !== null),
    text: visibleText,
  })

  function linkLine(step: number, line: LogLine) {
    window.history.replaceState(window.history.state, '', `#${runLogLineId(key, step, line.anchor)}`)
    setMarkedAnchor(line.anchor)
  }

  function toggleStep(step: number) {
    setOpenSteps((current) => {
      const next = new Set(current ?? [])
      if (!next.delete(step)) next.add(step)
      return next
    })
  }

  function stepBody(step: number, lines: readonly LogLine[]): ReactNode {
    if (!finished) {
      return <LogNote>{runEnd === null ? 'The log appears when this job finishes.' : 'Updating job status…'}</LogNote>
    }
    if (log.error && !log.value) {
      return (
        <p className="flex flex-wrap items-center gap-3 px-4 py-2 text-sm text-danger-strong" role="alert">
          {log.error}
          <Button onClick={log.retry} size="sm" variant="secondary">Retry</Button>
        </p>
      )
    }
    if (!log.value || log.value.state === 'pending') return <RunLogPlaceholder />
    if (log.value.state !== 'kept') return <LogNote>{githubJobLogAbsence(log.value, job)}</LogNote>
    return (
      <RunLogText
        currentMatch={search.current}
        empty="No output."
        focus={activeFocus}
        followTail={false}
        lineId={(line) => runLogLineId(key, step, line.anchor)}
        lines={lines}
        markedLine={markedLine}
        matches={search.byLine}
        onLinkLine={(line) => linkLine(step, line)}
        times={times}
        wrap={wrap}
      />
    )
  }

  return (
    <>
      <RunJobHeading
        detail={result.state === 'failed' && (failedStep || result.label !== 'failed') ? (
          <>
            <span className="font-medium text-danger-strong">{result.label}</span>
            {failedStep ? ` at ${failedStep.name}` : null}
            {job.started_at_unix === null ? null : <> · <RunDuration end={result.completedAt} start={job.started_at_unix} /></>}
          </>
        ) : job.started_at_unix === null ? null : <RunDuration end={result.completedAt} start={job.started_at_unix} />}
        name={job.name}
        state={result.state}
        tools={parsed ? (
          <RunLogTools
            copyText={copyText}
            onToggleTimes={() => setTimes((value) => !value)}
            onToggleWrap={() => setWrap((value) => !value)}
            search={search}
            times={times}
            wrap={wrap}
          />
        ) : null}
      />
      <div className="lg:min-h-0 lg:flex-1 lg:overflow-y-auto">
        {log.value?.state === 'kept' && log.value.truncated ? (
          <p className="border-b border-border px-4 py-2 text-xs text-muted-foreground">
            Showing the end of a long log.{' '}
            <a className={LINK_CLASS} href={job.html_url} rel="noopener noreferrer" target="_blank">Full log</a>
          </p>
        ) : null}
        {job.steps.length > 0 ? (
          <ol aria-label="Steps">
            {job.steps.map((step) => {
              const { state, completedAt } = githubSettledResult(step, result.completedAt, finished || runEnd !== null)
              return (
                <RunStepRow
                  completedAt={completedAt}
                  key={step.number}
                  name={step.name}
                  onToggle={() => toggleStep(step.number)}
                  open={shownSteps.has(step.number)}
                  panelId={`${runJobPanelId(key)}-step-${step.number}`}
                  startedAt={step.started_at_unix}
                  state={state}
                >
                  {stepBody(step.number, parsed?.stepLines.get(step.number) ?? NO_LINES)}
                </RunStepRow>
              )
            })}
          </ol>
        ) : (
          <>
            <LogNote>{finished ? 'No steps ran.' : runEnd === null ? 'Steps appear once a runner picks up this job.' : 'Updating job status…'}</LogNote>
            {finished ? <section aria-label="Log">{stepBody(0, parsed?.lines ?? NO_LINES)}</section> : null}
          </>
        )}
      </div>
    </>
  )
}

function openingSteps(job: GitHubWorkflowJobResponse, link: RunJobLink | null): ReadonlySet<number> | null {
  const step = link?.step ?? githubOpeningStep(job)
  return step === null ? null : new Set([step])
}

function LogNote({ children }: { children: ReactNode }) {
  return <p className="px-4 py-2.5 text-sm text-muted-foreground">{children}</p>
}

function anchorFocus(link: RunJobLink | null): FocusRequest {
  const anchor = link?.line ?? null
  return anchor === null ? null : { kind: 'anchor', anchor }
}

function RunJobHeading({
  detail,
  name,
  state,
  tools,
}: {
  detail: ReactNode
  name: string
  state: string
  tools: ReactNode
}) {
  return (
    <div className="flex min-h-12 flex-none flex-wrap items-center gap-x-2.5 gap-y-1.5 border-b border-border py-2 pl-4 pr-3">
      <span className="flex min-w-0 items-center gap-2.5 max-lg:sr-only">
        <RunStatusIcon state={state} />
        <h2 className="min-w-0 break-words text-[15px] font-semibold leading-5" title={name}>{runJobShortName(name)}</h2>
      </span>
      {detail ? <span className="min-w-0 text-xs text-muted-foreground">{detail}</span> : null}
      {tools ? <div className="ml-auto flex min-w-0 items-center gap-1 max-sm:w-full">{tools}</div> : null}
    </div>
  )
}

function RunStepRow({
  children,
  completedAt,
  name,
  onToggle,
  open,
  panelId,
  startedAt,
  state,
}: {
  children: ReactNode
  completedAt: number | null
  name: string
  onToggle: () => void
  open: boolean
  panelId: string
  startedAt: number | null
  state: string
}) {
  return (
    <li className="border-b border-border">
      <button
        aria-controls={panelId}
        aria-expanded={open}
        className={cn(
          'sticky top-0 z-10 grid h-9 w-full grid-cols-[0.875rem_0.875rem_minmax(0,1fr)_auto] items-center gap-2.5 bg-background px-4 text-left outline-none transition-colors hover:bg-muted focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring',
          open && 'border-b border-border bg-card',
        )}
        onClick={onToggle}
        type="button"
      >
        <ChevronRight
          aria-hidden="true"
          className={cn('size-3.5 text-muted-foreground transition-transform', open && 'rotate-90')}
        />
        <RunStatusIcon state={state} />
        <span className="truncate text-[13.5px] font-medium">{name}</span>
        <span className="flex items-center gap-2.5 text-xs text-muted-foreground">
          {state === 'skipped' ? 'Skipped' : <RunDuration end={completedAt} start={startedAt} />}
        </span>
      </button>
      {open ? (
        <section aria-label={`${name} output`} className="scroll-mt-9 bg-card" id={panelId}>
          {children}
        </section>
      ) : null}
    </li>
  )
}
