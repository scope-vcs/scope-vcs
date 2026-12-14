import type {
  GitHubWorkflowJobLogResponse,
  GitHubWorkflowJobResponse,
  GitHubWorkflowRunDetailResponse,
  GitHubWorkflowRunResponse,
  GitHubWorkflowStepResponse,
} from '@/api/types.generated'
import { githubRunResult } from './github-run-status'
import { readLogLines, type LogLine, type LogStamp } from './run-log-lines'

export function isGitHubRunId(runId: string) {
  return /^\d+$/.test(runId)
}

export function githubJobKey(job: Pick<GitHubWorkflowJobResponse, 'id'>) {
  return String(job.id)
}

export function githubRunCanChange({ jobs, run }: GitHubWorkflowRunDetailResponse) {
  return run.status !== 'completed' || jobs.length === 0 || jobs.some((job) => job.status !== 'completed')
}

export function githubRunEnd({ status, updated_at_unix }: GitHubWorkflowRunResponse) {
  return status === 'completed' ? updated_at_unix : null
}

export function githubSettledResult(
  item: Pick<GitHubWorkflowStepResponse, 'status' | 'conclusion' | 'completed_at_unix'>,
  settledEnd: number | null,
  settled = settledEnd !== null,
) {
  const result = githubRunResult(item.status, item.conclusion)
  return {
    ...result,
    state: settled && result.state === 'running' ? 'pending' : result.state,
    completedAt: item.completed_at_unix ?? settledEnd,
  }
}

export function githubJobFailedStep(job: GitHubWorkflowJobResponse) {
  return githubRunResult(job.status, job.conclusion).state === 'failed'
    ? job.steps.find((step) => githubRunResult(step.status, step.conclusion).state === 'failed') ?? null
    : null
}

export type GitHubJobLog = {
  lines: LogLine[]
  stepLines: ReadonlyMap<number, LogLine[]>
}

type LogStep = Pick<GitHubWorkflowStepResponse, 'number' | 'name' | 'started_at_unix' | 'conclusion'>

export function githubJobLog(
  text: string,
  steps: readonly LogStep[],
): GitHubJobLog {
  const lines = readLogLines(text, (stamps) => githubLineSteps(stamps, steps))
  const stepLines = new Map<number, LogLine[]>(steps.map((step) => [step.number, []]))
  for (const line of lines) stepLines.get(line.step)?.push(line)
  return { lines, stepLines }
}

function githubLineSteps(stamps: readonly LogStamp[], steps: readonly LogStep[]) {
  const started = steps.flatMap(({ conclusion, started_at_unix, number, name }) =>
    conclusion === 'skipped' || started_at_unix === null ? [] : [{ number, name, second: started_at_unix }])
  const owners: number[] = []
  let owner = (started[0] ?? steps[0])?.number ?? 0
  let cursor = 0
  let previousSecond: number | null = null
  for (const { second, name, number } of started) {
    while (cursor < stamps.length && (stamps[cursor]?.second ?? -1) < second) cursor++
    if (cursor >= stamps.length) break
    const marker = runnerBoundary(stamps, cursor, second, name)
    const startsBeforeLog = stamps[cursor]?.second !== second
    if (marker === null && !startsBeforeLog && second === previousSecond) continue
    const boundary = marker ?? cursor
    while (owners.length < boundary) owners.push(owner)
    owner = number
    previousSecond = second
    cursor = startsBeforeLog ? boundary : boundary + 1
  }
  while (owners.length < stamps.length) owners.push(owner)
  return owners
}

function runnerBoundary(stamps: readonly LogStamp[], start: number, second: number, name: string) {
  for (let index = start; index < stamps.length; index++) {
    const stamp = stamps[index]
    if (!stamp || stamp.second !== second) break
    if (startsStep(stamp.content, name)) return index
  }
  return null
}

function startsStep(content: string, name: string) {
  if (name === 'Set up job') return true
  if (name === 'Complete job') return content.startsWith('Cleaning up orphan processes')
  if (name === 'Initialize containers' && content.startsWith('##[group]Checking docker version')) return true
  if (name === 'Stop containers' && /^(?:##\[group\])?(?:Stop and remove container|Remove container network)/.test(content)) return true
  if (name.startsWith('Post ') && content.startsWith('Post job cleanup.')) return true
  return content.startsWith('##[group]Run ')
}

export function githubFailureFocus(lines: readonly LogLine[]) {
  let exception: LogLine | undefined
  for (const line of lines) {
    if (line.kind === 'error') {
      return line.text.startsWith('Process completed with exit code ') ? exception ?? line : line
    }
    if (line.kind === 'output' && /^\s*[a-zA-Z]*Error(?: \[\w+\])?:/.test(line.text)) exception = line
  }
  return undefined
}

export function githubOpeningStep(job: GitHubWorkflowJobResponse): number | null {
  const failed = githubJobFailedStep(job)
  if (failed) return failed.number
  const running = job.status === 'completed' ? undefined : job.steps.find((step) => step.status === 'in_progress')
  if (running) return running.number
  let longest: GitHubWorkflowStepResponse | null = null
  for (const step of job.steps) {
    if (stepSeconds(step) >= 0 && (!longest || stepSeconds(step) > stepSeconds(longest))) longest = step
  }
  return longest?.number ?? null
}

function stepSeconds({ completed_at_unix, started_at_unix }: GitHubWorkflowStepResponse) {
  return started_at_unix === null || completed_at_unix === null ? -1 : completed_at_unix - started_at_unix
}

export function githubJobLogAbsence(
  log: Exclude<GitHubWorkflowJobLogResponse, { state: 'kept' | 'pending' }>,
  job: Pick<GitHubWorkflowJobResponse, 'conclusion'>,
) {
  if (log.state === 'expired') return 'This log is no longer available.'
  return job.conclusion === 'skipped'
    ? 'This job was skipped, so it has no log.'
    : 'This job didn\'t run, so it has no log.'
}
