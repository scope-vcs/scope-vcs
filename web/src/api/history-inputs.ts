import {
  parseFilePath,
  parseRepoParams,
  parseReviewDiffRenderBudget,
  requiredText,
  trimmedOrNull,
} from './input-primitives'
import { parseViewId } from './repo-views'
import type { HistoryEntryDetailInput, HistoryEntryFileDiffInput, HistoryPageInput } from './types'
import type { HistoryFeed, ViewId } from './types.generated'

export function parseHistoryPageInput(input: unknown): HistoryPageInput {
  return {
    ...parseRepoParams(input),
    view: parseOptionalView(input),
    before: trimmedOrNull((input as { before?: unknown } | null)?.before),
    search: trimmedOrNull((input as { search?: unknown } | null)?.search),
    feed: parseHistoryFeed((input as { feed?: unknown } | null)?.feed),
  }
}

export function parseHistoryEntryDetailInput(input: unknown): HistoryEntryDetailInput {
  const entry = requiredText((input as Partial<HistoryEntryDetailInput> | null)?.entry, 'A history entry id is required.')
  return {
    ...parseRepoParams(input),
    view: parseOptionalView(input),
    entry,
  }
}

export function parseHistoryEntryFileDiffInput(input: unknown): HistoryEntryFileDiffInput {
  const data = input as Partial<HistoryEntryFileDiffInput> | null
  return {
    ...parseHistoryEntryDetailInput(input),
    budget: parseReviewDiffRenderBudget(data?.budget),
    path: parseFilePath(data?.path),
    visibility_change: parseVisibilityChange(data?.visibility_change),
  }
}

function parseOptionalView(input: unknown): ViewId | null {
  const view = (input as { view?: unknown } | null)?.view
  if (view === undefined || view === null || view === '') {
    return null
  }
  return parseViewId(view)
}

export function parseHistoryFeed(value: unknown): HistoryFeed {
  if (value === undefined || value === null || value === '') return 'updates'
  if (value === 'updates' || value === 'all' || value === 'visibility') return value
  throw new Error(`Unsupported history feed: ${typeof value === 'string' ? value : typeof value}`)
}

export function parseVisibilityChange(value: unknown): string | null {
  if (value === undefined || value === null || value === '') return null
  if (typeof value !== 'string' || !value.trim()) {
    throw new Error('A visibility change id must be a non-empty string.')
  }
  return value.trim()
}
