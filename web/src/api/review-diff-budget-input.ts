import type { ReviewDiffRenderBudget } from './types'

export function parseReviewDiffRenderBudget(value: unknown): ReviewDiffRenderBudget {
  if (value === 'full' || value === 'standard') return value
  throw new Error('budget must be full or standard.')
}

export function setReviewDiffFormat(search: URLSearchParams, budget: ReviewDiffRenderBudget) {
  if (budget === 'standard') search.set('format', 'hunks')
}
