import { createApiClient } from '@/api/client'
import { renderReviewFileDiff } from '@/features/code-render/code-render-server'
import { parseHistoryFeed } from './history-inputs'
import { reviewDiffFormat } from './review-diff-budget-input'
import { parseViewId } from './repo-views'
import type {
  HistoryEntryDetailInput,
  HistoryEntryFileDiffInput,
  HistoryPageInput,
  ReviewFileDiff,
} from './types'
import type {
  HistoryEntryDetailResponse,
  HistoryPageResponse,
} from './types.generated'
import { apiPath } from './paths'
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

export async function loadHistoryPageForRequest(
  data: HistoryPageInput,
  signal?: AbortSignal,
): Promise<HistoryPageResponse> {
  return createApiClient().get(
    apiPath('repoHistory', data, {
      view: data.view && parseViewId(data.view),
      before: data.before,
      search: data.search,
      feed: parseHistoryFeed(data.feed),
    }),
    HistoryPageResponseValidator,
    { auth: 'optional', signal },
  )
}

export async function loadHistoryEntryForRequest(
  data: HistoryEntryDetailInput,
): Promise<HistoryEntryDetailResponse> {
  return createApiClient().get(
    apiPath('repoHistoryEntry', { ...data, entry_id: data.entry }, { view: data.view && parseViewId(data.view) }),
    HistoryEntryDetailResponseValidator,
    { auth: 'optional' },
  )
}

export async function loadHistoryEntryFileDiffForRequest(
  data: HistoryEntryFileDiffInput,
  signal?: AbortSignal,
): Promise<ReviewFileDiff> {
  const diff = await createApiClient().get(
    apiPath('repoHistoryEntryFileDiff', { ...data, entry_id: data.entry }, {
      view: parseViewId(data.view),
      path: data.path,
      visibility_change: data.visibility_change,
      format: reviewDiffFormat(data.budget),
    }),
    ReviewFileDiffResponseValidator,
    { auth: 'optional', signal },
  )

  return renderReviewFileDiff(diff, data.budget, signal)
}
