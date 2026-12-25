import assert from 'node:assert/strict'
import test from 'node:test'
import type { HistoryEntrySummaryResponse, HistoryPageResponse } from '../../api/types.generated'
import { historyFeedResource, loadMoreHistory } from './history-resource-cache'
import '../../lib/page-state-test-fixtures'

const page = (next_cursor: string | null, ...ids: string[]) => ({
  entries: ids.map((source_id) => ({ source_id }) as HistoryEntrySummaryResponse),
  next_cursor,
}) as HistoryPageResponse
const shown = () => historyFeedResource.peek('feed')?.entries.map(({ source_id }) => source_id)

test('loading older history never replaces a refresh that is bringing in a new push', async () => {
  historyFeedResource.write('feed', page('older', 'first'), '1')
  let finishRefresh!: (value: HistoryPageResponse) => void
  const refresh = historyFeedResource.ensure('feed', '2', () => new Promise((resolve) => { finishRefresh = resolve }))
  await Promise.resolve()

  await loadMoreHistory('feed', async () => page(null, 'oldest'))
  finishRefresh(page('older', 'push', 'first'))
  await refresh
  assert.deepEqual(shown(), ['push', 'first'])

  await loadMoreHistory('feed', async () => page(null, 'oldest'))
  assert.deepEqual(shown(), ['push', 'first', 'oldest'], 'older pages load once the refresh is done')
})
