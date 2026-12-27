import assert from 'node:assert/strict'
import test, { mock } from 'node:test'
import type { RepoChangeEvent } from '../../api/types.generated'
import '../../lib/page-state-test-fixtures'
import { joinRequestRefreshes } from './repo-refresh-joining'
import { topicsOf } from './repo-resource'

const event = (kind: RepoChangeEvent['kind'], version = 0): RepoChangeEvent => ({ repo_id: 'repo', incarnation_id: 'incarnation', kind, version })
const requestChanged = (request_id: string) => event({ RequestStateChanged: { request_id, view: 'public' } })

function joining() {
  mock.timers.enable({ apis: ['setTimeout'] })
  const refreshes: string[][] = []
  const joined = joinRequestRefreshes((changes) => refreshes.push(changes.map(({ topic, requestId }) => requestId ? `${topic} ${requestId}` : topic)))
  return {
    hear: (heard: RepoChangeEvent) => joined.onEvent(heard, topicsOf(heard)),
    refreshed: () => refreshes.splice(0),
    listRefreshes: () => refreshes.splice(0).filter((topics) => topics.includes('summary')).length,
    stop: () => joined.stop(),
  }
}

test('a burst about many requests refreshes the lists at once, then a few times, and always after its last change', (t) => {
  t.after(() => mock.timers.reset())
  const { hear, listRefreshes } = joining()
  for (const burst of ['first', 'second']) {
    hear(requestChanged('one'))
    assert.equal(listRefreshes(), 1, `the ${burst} burst shows its first change at once`)
    for (let count = 0; count < 100; count++) {
      mock.timers.tick(100)
      hear(requestChanged(`request-${count}`))
      if (count % 10 === 0) hear(event({ GitHubWorkflowRunChanged: { github_run_id: 7 } }))
    }
    assert.equal(listRefreshes(), 4, `the ${burst} burst`)
    mock.timers.tick(3_000)
    assert.equal(listRefreshes(), 1, `the last change of the ${burst} burst`)
    mock.timers.tick(60_000)
    assert.equal(listRefreshes(), 0)
  }
})

test('an open request, its access and everything else never wait, and leaving the page loses nothing', (t) => {
  t.after(() => mock.timers.reset())
  const { hear, refreshed, stop } = joining()
  hear(requestChanged('one'))
  refreshed()
  hear(requestChanged('two'))
  assert.deepEqual(refreshed(), [['request two', 'requestHead two']])
  hear(event({ RepositoryChanged: { reason: 'member-removed' } }, 4))
  assert.deepEqual(refreshed(), [['requestList', 'summary', 'summary', 'repository', 'content', 'requestList', 'request', 'requestTimeline']])
  mock.timers.tick(60_000)
  assert.deepEqual(refreshed(), [])
  hear(requestChanged('one'))
  hear(event({ RequestTimelineChanged: { request_id: 'one', discussion_id: 'talk', through_position: 2, view: 'public' } }))
  assert.deepEqual(refreshed().at(-1), ['requestDiscussion one'])
  stop()
  assert.deepEqual(refreshed(), [['requestList']])
  mock.timers.tick(60_000)
  assert.deepEqual(refreshed(), [])
})
