import { execFile, spawn } from 'node:child_process'
import { promisify } from 'node:util'
import { fileURLToPath, pathToFileURL } from 'node:url'
import path from 'node:path'

const execFileAsync = promisify(execFile)
const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const VALID_SCOPES = new Set(['changed', 'all'])
const WORKFLOW = 'release.yml'
const RELEASE_JOB_NAMES = new Set(['CLI release / Publish CLI release', 'Deploy production'])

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
  onRunReady = null,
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

  const effectiveScope = dispatched ? scope : null
  if (onRunReady) {
    onRunReady({
      runId: run.databaseId,
      url: run.url,
      headSha: run.headSha,
      dispatched,
      scope: effectiveScope,
      requestedScope: scope,
    })
  }

  let conclusion = 'in_progress'
  let failedLog = null
  let failingJobs = []
  let deployedJobs = []
  let noChanges = false

  if (watch) {
    let watchFailed = false
    try {
      await gh(['run', 'watch', String(run.databaseId), '--exit-status'])
      conclusion = 'success'
    } catch {
      watchFailed = true
      conclusion = 'failure'
    }

    const details = parseJson(
      await gh(['run', 'view', String(run.databaseId), '--json', 'jobs,conclusion']),
      'release run details',
    )
    const jobs = details.jobs ?? []
    conclusion = details.conclusion || (watchFailed ? 'failure' : 'success')
    failingJobs = jobs
      .filter((job) => job.conclusion && job.conclusion !== 'success' && job.conclusion !== 'skipped')
      .map((job) => job.name)
    deployedJobs = jobs
      .filter((job) => RELEASE_JOB_NAMES.has(job.name) && job.conclusion === 'success')
      .map((job) => job.name)
    if (conclusion === 'success' && deployedJobs.length === 0) {
      noChanges = true
    }
    if (watchFailed || conclusion !== 'success') {
      failedLog = await gh(['run', 'view', String(run.databaseId), '--log-failed'])
    }
  }

  return {
    runId: run.databaseId,
    url: run.url,
    headSha: run.headSha,
    scope: effectiveScope,
    requestedScope: scope,
    dispatched,
    conclusion,
    deployedJobs,
    noChanges,
    failingJobs,
    failedLog,
  }
}

async function execGh(args) {
  if (args[0] === 'run' && args[1] === 'watch') {
    await new Promise((resolve, reject) => {
      const child = spawn('gh', args, { cwd: REPO_ROOT, stdio: 'inherit' })
      child.on('error', reject)
      child.on('close', (code) => {
        if (code === 0) resolve()
        else reject(new Error(`gh ${args.join(' ')} exited with code ${code}`))
      })
    })
    return ''
  }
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
    onRunReady: (info) => {
      const action = info.dispatched ? 'Dispatched release' : 'Watching in-progress release'
      console.log(`${action}: ${info.url}`)
      const scopeLine = info.scope
        ? info.scope
        : `existing in-progress run (requested --scope ${info.requestedScope} not applied)`
      console.log(`Scope: ${scopeLine}`)
    },
  })
  if (result.noChanges) {
    console.log(`Commit SHA: ${result.headSha}`)
    console.log('Deployed: none (no deployable changes selected)')
    console.log('Result: no_changes')
  } else {
    console.log(`Released SHA: ${result.headSha}`)
    if (result.deployedJobs.length > 0) {
      console.log(`Deployed: ${result.deployedJobs.join(', ')}`)
    }
    console.log(`Result: ${result.conclusion}`)
  }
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
