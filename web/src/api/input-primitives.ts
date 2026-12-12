import { parseRepositoryVersionSearch } from '../features/repo-detail/repository-version'
import { parseViewId } from './repo-views'
import type { RepoParams, ReviewDiffRenderBudget } from './types'
import type { ViewId } from './types.generated'
import type { ApiValidator } from './validators.generated'

export function parseRepoParams(input: unknown): RepoParams {
  const data = input as Partial<RepoParams> | null
  return {
    owner: repoSegment(data?.owner),
    repo: repoSegment(data?.repo),
  }
}

export function parseRepoViewInput(input: unknown): RepoParams & { view: ViewId } {
  return {
    ...parseRepoParams(input),
    view: parseViewId((input as { view?: unknown } | null)?.view),
  }
}

export function parseRepoVersionViewInput(input: unknown) {
  const { request, update } = (input ?? {}) as { request?: unknown; update?: unknown }
  return {
    ...parseRepoViewInput(input),
    ...parseRepositoryVersionSearch({ request, update }),
  }
}

function repoSegment(value: unknown) {
  const segment = typeof value === 'string' ? value.trim() : ''
  if (!segment) {
    throw new Error('Repository route is incomplete.')
  }
  if (segment.includes('/')) {
    throw new Error('Repository owner and name must be single path segments.')
  }
  return segment
}

export function object(input: unknown): Record<string, unknown> {
  if (!input || typeof input !== 'object' || Array.isArray(input)) {
    throw new Error('Input must be an object.')
  }
  return input as Record<string, unknown>
}

export function text(value: unknown, field: string, maxBytes: number, allowEmpty = false): string {
  if (typeof value !== 'string' || (!allowEmpty && !value.trim())) {
    throw new Error(`${field} must be a string${allowEmpty ? '' : ' that is not empty'}.`)
  }
  if (new TextEncoder().encode(value).length > maxBytes) {
    throw new Error(`${field} exceeds ${maxBytes} bytes.`)
  }
  return value
}

export function id(value: unknown, field: string): string {
  const result = text(value, field, 128).trim()
  if (/[\s/\\\p{Cc}]/u.test(result)) throw new Error(`${field} is invalid.`)
  return result
}

export function optionalId(value: unknown, field: string): string | undefined {
  return value === undefined ? undefined : id(value, field)
}

export function position(value: unknown, field: string, min = 0, max = Number.MAX_SAFE_INTEGER): number {
  if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < min || value > max) {
    throw new Error(`${field} must be an integer between ${min} and ${max}.`)
  }
  return value
}

export function validated<T>(label: string, validator: ApiValidator<T>, value: unknown): T {
  if (!validator(value)) throw new Error(`Invalid ${label} input.`)
  return value
}

export function requiredText(value: unknown, message: string) {
  const result = typeof value === 'string' ? value.trim() : ''
  if (!result) throw new Error(message)
  return result
}

export function trimmedOrNull(value: unknown) {
  return typeof value === 'string' ? value.trim() || null : null
}

export function optionalViewId(value: unknown) {
  return typeof value === 'string' && value ? parseViewId(value) : null
}

export function parseFilePath(value: unknown): string {
  if (typeof value !== 'string' || !value.trim()) {
    throw new Error('path must be a string that is not empty.')
  }
  if (new TextEncoder().encode(value).length > 4096) {
    throw new Error('path exceeds 4096 bytes.')
  }
  if (value.includes('\0')) throw new Error('path contains a NUL byte.')
  return value
}

export function parseReviewDiffRenderBudget(value: unknown): ReviewDiffRenderBudget {
  if (value === 'full' || value === 'standard') return value
  throw new Error('budget must be full or standard.')
}
