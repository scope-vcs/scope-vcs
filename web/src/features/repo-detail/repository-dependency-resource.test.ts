import assert from 'node:assert/strict'
import test from 'node:test'
import { TemporaryFailureError } from '../../api/temporary-failure'
import '../../lib/page-state-test-fixtures'
import { createRepositoryDependencyResource } from './repository-dependency-resource'

test('a dependency answer that was refused is not asked for again, and one that was lost is', async () => {
  const polls: Array<() => void> = []
  const resource = createRepositoryDependencyResource({
    name: 'dependencyPollTest',
    schedulePoll: (poll) => {
      polls.push(poll)
      return () => {}
    },
  })
  const fails = (error: Error) => resource.ensure('file', '', () => Promise.reject(error))

  await fails(new Error('API response exceeds the 8388608-byte limit.'))
  assert.equal(polls.length, 0)

  resource.invalidate('file')
  await fails(new TemporaryFailureError())
  assert.equal(polls.length, 1)
  polls[0]?.()
  await resource.ensure('file', '', () => Promise.resolve({ status: 'Ready' as const }))
  assert.equal(resource.peek('file')?.status, 'Ready')
  assert.equal(polls.length, 1)
})
