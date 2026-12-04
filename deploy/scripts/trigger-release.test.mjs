import assert from 'node:assert/strict'
import test from 'node:test'
import { parseReleaseArgs, runRelease } from './trigger-release.mjs'

test('parses valid release scopes and rejects invalid arguments', () => {
  assert.deepEqual(parseReleaseArgs([]), { help: false, scope: 'changed', watch: true })
  assert.deepEqual(parseReleaseArgs(['--scope', 'all', '--no-watch']), { help: false, scope: 'all', watch: false })
  assert.deepEqual(parseReleaseArgs(['--scope=changed']), { help: false, scope: 'changed', watch: true })
  assert.throws(() => parseReleaseArgs(['--scope', 'web']), /invalid scope/)
  assert.throws(() => parseReleaseArgs(['--branch', 'feat']), /unknown argument/)
})

test('watches an existing in-progress release instead of dispatching another', async () => {
  const calls = []
  const events = []
  const result = await runRelease({
    scope: 'all',
    onRunReady: (info) => events.push(['ready', info.runId, info.scope, info.requestedScope]),
    gh: async (args) => {
      calls.push(args)
      if (args[0] === 'run' && args[1] === 'list') {
        return JSON.stringify([{ databaseId: 42, url: 'https://example.test/runs/42', headSha: 'abc123' }])
      }
      if (args[0] === 'run' && args[1] === 'watch') {
        events.push(['watch', args[2]])
        return ''
      }
      if (args[0] === 'run' && args[1] === 'view') {
        return JSON.stringify({
          conclusion: 'success',
          jobs: [
            { name: 'Plan selected components', conclusion: 'success' },
            { name: 'Deploy production', conclusion: 'success' },
          ],
        })
      }
      throw new Error(`unexpected call: ${args.join(' ')}`)
    },
  })
  assert.equal(result.dispatched, false)
  assert.equal(result.runId, 42)
  assert.equal(result.scope, null)
  assert.equal(result.requestedScope, 'all')
  assert.equal(result.conclusion, 'success')
  assert.deepEqual(result.deployedJobs, ['Deploy production'])
  assert.equal(result.noChanges, false)
  assert.deepEqual(events, [
    ['ready', 42, null, 'all'],
    ['watch', '42'],
  ])
  assert.equal(calls.some((args) => args[0] === 'workflow'), false)
})

test('dispatches release.yml on main, verifies headSha against main tip, and watches completion', async () => {
  const calls = []
  let dispatchPolls = 0
  const result = await runRelease({
    scope: 'all',
    sleep: async () => {},
    gh: async (args) => {
      calls.push(args)
      if (args.includes('in_progress')) return '[]'
      if (args[0] === 'api') return 'deadbeef\n'
      if (args.includes('workflow_dispatch')) {
        dispatchPolls += 1
        return JSON.stringify([
          dispatchPolls <= 2
            ? { databaseId: 10, url: 'https://example.test/runs/10', headSha: 'older' }
            : { databaseId: 11, url: 'https://example.test/runs/11', headSha: 'deadbeef' },
        ])
      }
      if (args[0] === 'workflow') return ''
      if (args[0] === 'run' && args[1] === 'watch') return ''
      if (args[0] === 'run' && args[1] === 'view') {
        return JSON.stringify({
          conclusion: 'success',
          jobs: [
            { name: 'Plan selected components', conclusion: 'success' },
            { name: 'CLI release / Publish CLI release', conclusion: 'success' },
            { name: 'Deploy production', conclusion: 'success' },
          ],
        })
      }
      throw new Error(`unexpected call: ${args.join(' ')}`)
    },
  })
  assert.equal(result.dispatched, true)
  assert.equal(result.runId, 11)
  assert.equal(result.scope, 'all')
  assert.equal(result.headSha, 'deadbeef')
  assert.equal(result.conclusion, 'success')
  assert.deepEqual(result.deployedJobs, ['CLI release / Publish CLI release', 'Deploy production'])
  assert.equal(result.noChanges, false)
  assert.deepEqual(
    calls.find((args) => args[0] === 'workflow'),
    ['workflow', 'run', 'release.yml', '--ref', 'main', '-f', 'scope=all'],
  )
})

test('rejects a dispatched run whose headSha does not match main', async () => {
  let dispatchPolls = 0
  await assert.rejects(
    runRelease({
      sleep: async () => {},
      gh: async (args) => {
        if (args.includes('in_progress')) return '[]'
        if (args[0] === 'api') return 'main-sha\n'
        if (args.includes('workflow_dispatch')) {
          dispatchPolls += 1
          return JSON.stringify([
            dispatchPolls === 1
              ? { databaseId: 10, url: 'https://example.test/runs/10', headSha: 'older' }
              : { databaseId: 11, url: 'https://example.test/runs/11', headSha: 'wrong-sha' },
          ])
        }
        if (args[0] === 'workflow') return ''
        throw new Error(`unexpected call: ${args.join(' ')}`)
      },
    }),
    /expected main tip main-sha/,
  )
})

test('surfaces failing jobs and failed logs when watching a release fails', async () => {
  const result = await runRelease({
    gh: async (args) => {
      if (args.includes('in_progress')) {
        return JSON.stringify([{ databaseId: 99, url: 'https://example.test/runs/99', headSha: 'abc123' }])
      }
      if (args[0] === 'run' && args[1] === 'watch') throw new Error('exit 1')
      if (args.includes('--json')) {
        return JSON.stringify({
          conclusion: 'failure',
          jobs: [
            { name: 'Plan selected components', conclusion: 'success' },
            { name: 'Validate selected components', conclusion: 'failure' },
          ],
        })
      }
      if (args.includes('--log-failed')) return 'error: assertion failed\n'
      throw new Error(`unexpected call: ${args.join(' ')}`)
    },
  })
  assert.equal(result.conclusion, 'failure')
  assert.deepEqual(result.failingJobs, ['Validate selected components'])
  assert.equal(result.failedLog, 'error: assertion failed\n')
})

test('follows the exact run ID returned by workflow dispatch even when a newer run exists', async () => {
  const watched = []
  const result = await runRelease({
    sleep: async () => {},
    gh: async (args) => {
      if (args.includes('in_progress')) return '[]'
      if (args[0] === 'api') return 'main-sha\n'
      if (args.includes('workflow_dispatch')) {
        return JSON.stringify([{ databaseId: 100, url: 'https://example.test/runs/100', headSha: 'older' }])
      }
      if (args[0] === 'workflow') {
        return 'Created workflow_dispatch event: https://github.com/scope-vcs/scope-vcs/actions/runs/101\n'
      }
      if (args[0] === 'run' && args[1] === 'view' && args[2] === '101' && args.includes('databaseId,url,headSha')) {
        return JSON.stringify({ databaseId: 101, url: 'https://github.com/scope-vcs/scope-vcs/actions/runs/101', headSha: 'main-sha' })
      }
      if (args[0] === 'run' && args[1] === 'view' && args[2] === '101' && args.includes('jobs,conclusion')) {
        return JSON.stringify({
          conclusion: 'success',
          jobs: [
            { name: 'Plan selected components', conclusion: 'success' },
            { name: 'CLI release / Publish CLI release', conclusion: 'skipped' },
            { name: 'Deploy production', conclusion: 'skipped' },
          ],
        })
      }
      if (args[0] === 'run' && args[1] === 'watch') {
        watched.push(args[2])
        return ''
      }
      throw new Error(`unexpected call: ${args.join(' ')}`)
    },
  })
  assert.equal(result.runId, 101)
  assert.deepEqual(watched, ['101'])
  assert.equal(result.noChanges, true)
  assert.deepEqual(result.deployedJobs, [])
})

test('rejects ambiguous concurrent dispatches instead of watching an unrelated run', async () => {
  let dispatchPolls = 0
  await assert.rejects(
    runRelease({
      sleep: async () => {},
      gh: async (args) => {
        if (args.includes('in_progress')) return '[]'
        if (args[0] === 'api') return 'main-sha\n'
        if (args.includes('workflow_dispatch')) {
          dispatchPolls += 1
          return JSON.stringify(
            dispatchPolls === 1
              ? [{ databaseId: 100, url: 'https://example.test/runs/100', headSha: 'older' }]
              : [
                  { databaseId: 102, url: 'https://example.test/runs/102', headSha: 'main-sha' },
                  { databaseId: 101, url: 'https://example.test/runs/101', headSha: 'main-sha' },
                ],
          )
        }
        if (args[0] === 'workflow') return ''
        throw new Error(`unexpected call: ${args.join(' ')}`)
      },
    }),
    /ambiguous release dispatch/,
  )
})
