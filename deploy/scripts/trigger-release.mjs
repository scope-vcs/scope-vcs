import { execFile } from 'node:child_process'
import { promisify } from 'node:util'
import { fileURLToPath, pathToFileURL } from 'node:url'
import path from 'node:path'

const execFileAsync = promisify(execFile)
const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const VALID_SCOPES = new Set(['changed', 'all'])
const WORKFLOW = 'release.yml'

function extractDispatchedRunId(output) {
  if (typeof output !== 'string') return null
  const urlMatch = output.match(/\/actions\/runs\/(\d+)/)
  if (urlMatch) return Number(urlMatch[1])
  const trimmed = output.trim()
  if (trimmed.startsWith('{')) {
    try {
      const parsed = JSON.parse(trimmed)
      const id = parsed.workflow_run_id ?? parsed.databaseId ?? parsed.id
      if (Number.isInteger(id) && id > 0) return id
    } catch {
      return null
    }
  }
  return null
}

export function parseReleaseArgs(argv) {
  let scope = 'changed'
  let watch = true
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === '--help' || arg === '-h') return { help: true, scope, watch }
    if (arg === '--no-watch') {
      watch = false
      continue
    }
    if (arg === '--scope') {
      scope = argv[index + 1] ?? ''
      index += 1
      continue
    }
    if (arg.startsWith('--scope=')) {
      scope = arg.slice('--scope='.length)
      continue
    }
    throw new Error(`unknown argument: ${arg}`)
  }
  if (!VALID_SCOPES.has(scope)) {
    throw new Error(`invalid scope "${scope}"; expected "changed" or "all"`)
  }
  return { help: false, scope, watch }
}

function parseJson(output, label) {
  try {
    return JSON.parse(output)
  } catch (error) {
    throw new Error(`could not parse ${label}: ${error.message}`)
  }
}

export async function runRelease({
  scope = 'changed',
  watch = true,
  gh,
  sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  pollAttempts = 15,
  pollIntervalMs = 2_000,
}) {
  if (!VALID_SCOPES.has(scope)) {
    throw new Error(`invalid scope "${scope}"; expected "changed" or "all"`)
  }

  const inProgress = parseJson(
    await gh(['run', 'list', '-w', WORKFLOW, '-s', 'in_progress', '-L', '1', '--json', 'databaseId,url,headSha']),
    'in-progress release runs',
  )

  let run = inProgress[0] ?? null
  let dispatched = false

  if (!run) {
    const mainSha = (await gh(['api', 'repos/:owner/:repo/git/ref/heads/main', '--jq', '.object.sha'])).trim()
    if (!mainSha) throw new Error('could not resolve main head SHA')

    const priorRuns = parseJson(
      await gh(['run', 'list', '-w', WORKFLOW, '-e', 'workflow_dispatch', '-L', '1', '--json', 'databaseId,url,headSha']),
      'prior workflow_dispatch runs',
    )
    const priorId = priorRuns[0]?.databaseId ?? null

    const dispatchOutput = await gh(['workflow', 'run', WORKFLOW, '--ref', 'main', '-f', `scope=${scope}`])
    dispatched = true

    const dispatchedId = extractDispatchedRunId(dispatchOutput)
    if (dispatchedId !== null) {
      const viewed = parseJson(
        await gh(['run', 'view', String(dispatchedId), '--json', 'databaseId,url,headSha']),
        'dispatched release run',
      )
      if (viewed.headSha !== mainSha) {
        throw new Error(`dispatched release run ${viewed.databaseId} targets ${viewed.headSha}, expected main tip ${mainSha}`)
      }
      run = viewed
    } else {
      for (let attempt = 0; attempt < pollAttempts; attempt += 1) {
        const latestRuns = parseJson(
          await gh(['run', 'list', '-w', WORKFLOW, '-e', 'workflow_dispatch', '-L', '10', '--json', 'databaseId,url,headSha']),
          'dispatched release run',
        )
        const newRuns = latestRuns.filter((candidate) => priorId === null || candidate.databaseId > priorId)
        if (newRuns.length > 1) {
          const ids = newRuns.map((candidate) => candidate.databaseId).join(', ')
          throw new Error(`ambiguous release dispatch: multiple new workflow_dispatch runs appeared (${ids})`)
        }
        const candidate = newRuns[0]
        if (candidate) {
          if (candidate.headSha !== mainSha) {
            throw new Error(`dispatched release run ${candidate.databaseId} targets ${candidate.headSha}, expected main tip ${mainSha}`)
          }
          run = candidate
          break
        }
        if (attempt + 1 < pollAttempts) await sleep(pollIntervalMs)
      }
    }

    if (!run) {
      throw new Error('dispatched release workflow did not appear in GitHub Actions')
    }
  }

  let conclusion = 'in_progress'
  let failedLog = null
  let failingJobs = []

  if (watch) {
    try {
      await gh(['run', 'watch', String(run.databaseId), '--exit-status'])
      conclusion = 'success'
    } catch {
      conclusion = 'failure'
      const details = parseJson(
        await gh(['run', 'view', String(run.databaseId), '--json', 'jobs,conclusion']),
        'failed release run details',
      )
      conclusion = details.conclusion || 'failure'
      failingJobs = (details.jobs ?? [])
        .filter((job) => job.conclusion && job.conclusion !== 'success' && job.conclusion !== 'skipped')
        .map((job) => job.name)
      failedLog = await gh(['run', 'view', String(run.databaseId), '--log-failed'])
    }
  }

  return {
    runId: run.databaseId,
    url: run.url,
    headSha: run.headSha,
    scope,
    dispatched,
    conclusion,
    failingJobs,
    failedLog,
  }
}

async function execGh(args) {
  const { stdout } = await execFileAsync('gh', args, {
    cwd: REPO_ROOT,
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024,
  })
  return stdout
}

async function main() {
  let options
  try {
    options = parseReleaseArgs(process.argv.slice(2))
  } catch (error) {
    console.error(`${error.message}\nusage: ./dev/release [--scope changed|all] [--no-watch]`)
    process.exitCode = 2
    return
  }
  if (options.help) {
    console.log('usage: ./dev/release [--scope changed|all] [--no-watch]')
    return
  }

  const result = await runRelease({
    scope: options.scope,
    watch: options.watch,
    gh: execGh,
  })
  const action = result.dispatched ? 'Dispatched release' : 'Watching in-progress release'
  console.log(`${action}: ${result.url}`)
  console.log(`Released SHA: ${result.headSha}`)
  console.log(`Scope: ${result.scope}`)
  console.log(`Result: ${result.conclusion}`)
  if (result.conclusion !== 'success' && result.conclusion !== 'in_progress') {
    if (result.failingJobs.length > 0) {
      console.error(`Failing jobs: ${result.failingJobs.join(', ')}`)
    }
    if (result.failedLog) {
      console.error(result.failedLog.split('\n').slice(-80).join('\n'))
    }
    process.exitCode = 1
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  await main()
}
