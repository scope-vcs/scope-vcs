import assert from 'node:assert/strict'
import test from 'node:test'
import { TemporaryFailureError } from '../../api/temporary-failure'
import { readUntilAnswered } from './use-repo-return'

async function run(answers: Array<Error | null>, leaveAfter = Infinity) {
  const waits: number[] = []
  const page = new AbortController()
  let reads = 0
  let opened = 0
  await readUntilAnswered({
    onAnswer: () => { opened += 1 },
    random: () => 0,
    read: () => {
      const answer = answers[reads++]
      if (reads === leaveAfter) page.abort()
      return answer instanceof Error ? Promise.reject(answer) : Promise.resolve({})
    },
    signal: page.signal,
    wait: (milliseconds) => {
      waits.push(milliseconds)
      if (leaveAfter === 0) page.abort()
      return Promise.resolve()
    },
  })
  return { opened, reads, waits }
}

test('an unavailable repository is asked for twice more, then left alone', async () => {
  const lost = new TemporaryFailureError()
  assert.deepEqual(await run([lost, null]), { opened: 1, reads: 2, waits: [2_000, 16_000] })
  assert.deepEqual(await run([lost, lost, null]), { opened: 0, reads: 2, waits: [2_000, 16_000] })
})

test('a refusal ends the wait and leaving ends it at once', async () => {
  const lost = new TemporaryFailureError()
  assert.deepEqual(await run([new Error('repository not found')]), { opened: 1, reads: 1, waits: [2_000] })
  assert.deepEqual(await run([lost, null], 1), { opened: 0, reads: 1, waits: [2_000] })
  assert.deepEqual(await run([null], 0), { opened: 0, reads: 0, waits: [2_000] })
})
