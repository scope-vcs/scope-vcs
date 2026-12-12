import { createApiClient } from '@/api/client'
import { renderReviewFileDiff } from '@/features/code-render/code-render-server'
import { parseHistoryFeed } from './history-inputs'
import { apiPath } from './paths'
import { parseViewId } from './repo-views'
import type { HistoryEntryDetailInput, HistoryEntryFileDiffInput, HistoryPageInput } from './types'
import { ApiRouteTemplates } from './types.generated'
import {
  HistoryEntryDetailResponseValidator,
  HistoryPageResponseValidator,
  ReviewFileDiffResponseValidator,
} from './validators.generated'

export {
  parseHistoryEntryDetailInput,
  parseHistoryEntryFileDiffInput,
  parseHistoryPageInput,
} from './history-inputs'

export async function loadHistoryPageForRequest(data: HistoryPageInput, signal?: AbortSignal) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoHistory, data, {
      view: data.view && parseViewId(data.view),
      before: data.before,
      search: data.search,
      feed: parseHistoryFeed(data.feed),
    }),
    HistoryPageResponseValidator,
    { auth: 'optional', signal },
  )
}

export async function loadHistoryEntryForRequest(data: HistoryEntryDetailInput) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoHistoryEntry, { ...data, entry_id: data.entry }, {
      view: data.view && parseViewId(data.view),
    }),
    HistoryEntryDetailResponseValidator,
    { auth: 'optional' },
  )
}

export async function loadHistoryEntryFileDiffForRequest(data: HistoryEntryFileDiffInput, signal?: AbortSignal) {
  const diff = await createApiClient().get(
    apiPath(ApiRouteTemplates.repoHistoryEntryFileDiff, { ...data, entry_id: data.entry }, {
      view: parseViewId(data.view),
      path: data.path,
      visibility_change: data.visibility_change,
      format: data.budget === 'standard' ? 'hunks' : undefined,
    }),
    ReviewFileDiffResponseValidator,
    { auth: 'optional', signal },
  )
  return renderReviewFileDiff(diff, data.budget, signal)
}
