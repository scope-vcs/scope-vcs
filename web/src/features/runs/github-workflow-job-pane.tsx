import type { GitHubWorkflowJobLogResponse, GitHubWorkflowJobResponse } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { useCachedResource, useRetryOnReconnect } from '@/lib/use-cached-resource'
import { useCallback, useMemo, useState, type ReactNode } from 'react'
import {
  githubFailureFocus,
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

type FocusRequest = { kind: 'anchor' | 'first-error' } | null

export function GitHubWorkflowJobPane({
  includedLog,
  job,
  link,
  loadLog,
  multiple,
  runEnd,
  runId,
  scope,
}: {
  includedLog: GitHubWorkflowJobLogResponse | null
  job: GitHubWorkflowJobResponse
  link: RunJobLink | null
  loadLog: (jobId: string, signal: AbortSignal) => Promise<GitHubWorkflowJobLogResponse>
  multiple: boolean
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

  const linkedStep = useMemo(() => {
    if (link?.line && parsed) return lineByAnchor(parsed.lines, link.line)?.step ?? link.step
    return link?.step ?? null
  }, [link, parsed])
  const [seenLink, setSeenLink] = useState(link)
  const [seenStep, setSeenStep] = useState(linkedStep)
  const [openSteps, setOpenSteps] = useState<ReadonlySet<number> | null>(() => openingSteps(job, linkedStep))
  const [markedAnchor, setMarkedAnchor] = useState(link?.line ?? null)
  const [focusRequest, setFocusRequest] = useState<FocusRequest>(
    openingFocus(link, failedStep !== null),
  )
  if (link !== seenLink || linkedStep !== seenStep) {
    setSeenLink(link)
    setSeenStep(linkedStep)
    if (linkedStep !== null) setOpenSteps((current) => new Set([...current ?? [], linkedStep]))
    setMarkedAnchor(link?.line ?? null)
    setFocusRequest(openingFocus(link, failedStep !== null))
  }
  if (openSteps === null) {
    const opening = githubOpeningStep(job)
    if (opening !== null) {
      setOpenSteps(new Set([opening]))
      if (failedStep && focusRequest === null) setFocusRequest({ kind: 'first-error' })
    }
  }
  if (search.focus && focusRequest !== null) setFocusRequest(null)

  const markedLine = useMemo(
    () => (parsed ? lineByAnchor(parsed.lines, markedAnchor)?.number ?? null : null),
    [markedAnchor, parsed],
  )
  const failureLine = useMemo(() => failedStep && parsed
    ? githubFailureFocus(parsed.stepLines.get(failedStep.number) ?? NO_LINES)
    : null, [failedStep, parsed])
  const focus = useMemo<RunLogFocus | null>(() => {
    if (!focusRequest) return null
    const line = focusRequest.kind === 'anchor' ? markedLine : failureLine?.number
    return line ? { line } : null
  }, [failureLine, focusRequest, markedLine])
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
    setFocusRequest(null)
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
        lineId={(line) => runLogLineId(key, step, line.anchor)}
        lines={lines}
        markedLine={focus?.line ?? markedLine}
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
        detail={(
          <>
            {result.label !== 'failed' && result.label !== 'succeeded' && (
              <span className={cn('capitalize', result.state === 'failed' && 'text-danger-strong')}>{result.label}</span>
            )}
            {job.started_at_unix !== null && (
              <span className={multiple ? 'lg:sr-only' : undefined}>
                <span className="sr-only">Job duration </span>
                <RunDuration end={result.completedAt} start={job.started_at_unix} />
              </span>
            )}
            {failedStep && failureLine ? (
              <button
                className="font-medium text-danger-strong underline-offset-4 hover:underline"
                onClick={() => {
                  search.release()
                  linkLine(failedStep.number, failureLine)
                  setOpenSteps((current) => new Set([...current ?? [], failedStep.number]))
                  setFocusRequest({ kind: 'anchor' })
                }}
                title={`${failedStep.name}, line ${failureLine.number}`}
                type="button"
              >
                Jump to failure
              </button>
            ) : null}
          </>
        )}
        multiple={multiple}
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
      <div className={cn('-mx-2 pb-6 lg:min-h-0 lg:flex-1 lg:overflow-y-auto', parsed && 'max-lg:[--log-tools:3.5rem]')}>
        {log.value?.state === 'kept' && log.value.truncated ? (
          <p className="px-2 py-2 text-xs text-muted-foreground">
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

function openingSteps(job: GitHubWorkflowJobResponse, linkedStep: number | null): ReadonlySet<number> | null {
  const step = linkedStep ?? githubOpeningStep(job)
  return step === null ? null : new Set([step])
}

function LogNote({ children }: { children: ReactNode }) {
  return <p className="px-4 py-2.5 text-sm text-muted-foreground">{children}</p>
}

function openingFocus(link: RunJobLink | null, failed: boolean): FocusRequest {
  if (link?.line) return { kind: 'anchor' }
  return failed ? { kind: 'first-error' } : null
}

function RunJobHeading({
  detail,
  multiple,
  name,
  state,
  tools,
}: {
  detail: ReactNode
  multiple: boolean
  name: string
  state: string
  tools: ReactNode
}) {
  return (
    <div className="contents lg:flex lg:flex-wrap lg:items-center lg:gap-x-3 lg:py-2">
      <div className="flex min-h-8 min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
        <div className={cn('flex min-w-0 items-center gap-2', multiple && 'max-lg:sr-only')}>
          <RunStatusIcon state={state} />
          <h2 className="min-w-0 wrap-anywhere text-base font-semibold leading-5" title={name}>{multiple ? runJobShortName(name) : name}</h2>
        </div>
        <span className="inline-flex flex-wrap items-center gap-x-3 text-[13px] text-muted-foreground">{detail}</span>
      </div>
      {tools}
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
    <li>
      <button
        aria-controls={panelId}
        aria-expanded={open}
        className={cn(
          'sticky top-[var(--log-tools,0px)] z-10 grid min-h-10 w-full grid-cols-[0.875rem_0.875rem_minmax(0,1fr)_auto] items-center gap-2.5 rounded-sm bg-background px-2 py-2 text-left outline-none transition-colors hover:bg-muted focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring',
          open && 'rounded-b-none bg-muted/60',
          state === 'failed' && 'text-danger-strong',
        )}
        onClick={onToggle}
        type="button"
      >
        <ChevronRight
          aria-hidden="true"
          className={cn('size-3.5 text-muted-foreground transition-transform', open && 'rotate-90')}
        />
        <RunStatusIcon state={state} />
        <span className="wrap-anywhere text-sm font-medium" title={name}>
          {name.replace(/@([a-f0-9]{7})[a-f0-9]{33}$/i, '@$1')}
        </span>
        <span className="flex items-center gap-2.5 text-xs text-muted-foreground">
          {state === 'skipped' ? 'Skipped' : <RunDuration end={completedAt} start={startedAt} />}
        </span>
      </button>
      {open ? (
        <section aria-label={`${name} output`} className="mb-2 scroll-mt-10 bg-card pb-1" id={panelId}>
          {children}
        </section>
      ) : null}
    </li>
  )
}
