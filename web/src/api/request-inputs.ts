import {
  id,
  object,
  optionalId,
  optionalViewId,
  parseFilePath,
  parseRepoParams,
  parseRepoVersionViewInput,
  parseReviewDiffRenderBudget,
  position,
  text,
  trimmedOrNull,
  validated,
} from './input-primitives'
import { parseViewId, parseZoneId } from './repo-views'
import type { ApproveRequestChecksInput, RequestParams, RepoParams } from './types'
import type {
  RepositoryReachabilityProfile,
  RequestCloseReason,
  RequestDiscussionLineRange,
  RequestQueueSection,
  ViewId,
  RequestBacklogSort,
  RequestBacklogWorking,
  RequestAttentionActionRequest,
} from './types.generated'
import type { RequestActionInput } from '../features/requests/detail/request-actions-api'
import type {
  AuthorizeRequestAutoMergeInput,
  CancelRequestAutoMergeInput,
} from '../features/requests/checks/request-auto-merge-api'
import type {
  CreateDiscussionInput,
  CreateReplyInput,
  LoadDiscussionsInput,
  LoadRepliesInput,
  MarkDiscussionReadInput,
  RequestDiscussionActionInput,
  UpdateDescriptionInput,
} from '../features/requests/discussion/request-discussion-api'
import type {
  FinishAttachmentInput,
  PrepareAttachmentInput,
  RetryAttachmentInput,
} from '../features/requests/attachments/request-attachment-api'
import {
  ApproveRequestChecksRequestValidator,
  AuthorizeRequestAutoMergeRequestValidator,
  CancelRequestAutoMergeRequestValidator,
  FinishRequestAttachmentRequestValidator,
  MergeRequestRequestValidator,
  PrepareRequestAttachmentRequestValidator,
  RepositoryVisibilityWhatIfRequestValidator,
  RetryRequestAttachmentRequestValidator,
  RequestAttentionActionRequestValidator,
  type ApiValidator,
} from './validators.generated'

export type LoadRequestStateInput = RequestParams & { presentation_version?: number }

export function parseRequestParams(input: unknown): RequestParams {
  const data = object(input)
  return { ...parseRepoParams(data), request_id: id(data.request_id, 'request_id') }
}

export function parseLoadRequestStateInput(input: unknown): LoadRequestStateInput {
  const data = object(input)
  return {
    ...parseRequestParams(data),
    presentation_version: data.presentation_version === undefined ? undefined : position(data.presentation_version, 'presentation_version'),
  }
}

export function parseRepoFileInput(input: unknown) {
  const data = object(input)
  return { ...parseRepoVersionViewInput(data), path: parseFilePath(data.path) }
}

export function parseRepoDependencyFileInput(input: unknown) {
  const data = object(input)
  return {
    ...parseRepoParams(data),
    path: parseFilePath(data.path),
    depth: data.depth === undefined ? undefined : position(data.depth, 'depth', 1),
    limit: data.limit === undefined ? undefined : position(data.limit, 'limit', 1),
  }
}

export function parseRepoViewDependencyFileInput(input: unknown) {
  const data = object(input)
  return { ...parseRepoDependencyFileInput(data), view: parseViewId(data.view) }
}

export function parseRepoDependencyReachabilityInput(input: unknown) {
  const data = object(input)
  return { ...parseRepoParams(data), path: parseFilePath(data.path), profile: parseReachabilityProfile(data.profile) }
}

export function parseRepoDependencyWhatIfInput(input: unknown) {
  const data = object(input)
  if (!Array.isArray(data.moves) || data.moves.length === 0 || data.moves.length > MAX_WHAT_IF_MOVES) {
    throw new Error(`moves must list between 1 and ${MAX_WHAT_IF_MOVES} files.`)
  }
  const body = validated('visibility simulation', RepositoryVisibilityWhatIfRequestValidator, {
    moves: data.moves.map((move: unknown) => {
      const entry = object(move)
      return { path: parseFilePath(entry.path), target_zone: parseZoneId(entry.target_zone) }
    }),
  })
  return { ...parseRepoParams(data), ...body }
}

export function parseRepoRequestDependencyDiffInput(input: unknown) {
  return parseRequestParams(input)
}

const MAX_WHAT_IF_MOVES = 32

function parseReachabilityProfile(value: unknown): RepositoryReachabilityProfile {
  if (value === 'All' || value === 'Production') return value
  throw new Error('profile must be All or Production.')
}

export function parseLoadRequestRevisionsInput(input: unknown) {
  const data = object(input)
  return {
    ...parseRequestParams(data),
    comparison: data.comparison === undefined ? undefined : parseRequestComparison(data.comparison),
    commit_oid: optionalId(data.commit_oid, 'commit_oid'),
    revision_id: optionalId(data.revision_id, 'revision_id'),
  }
}

export function parseLoadRequestRevisionDiffInput(input: unknown) {
  const data = object(input)
  return {
    ...parseRequestParams(data),
    budget: parseReviewDiffRenderBudget(data.budget),
    comparison: parseRequestComparison(data.comparison),
    commit_oid: data.comparison === 'commit' ? id(data.commit_oid, 'commit_oid') : optionalId(data.commit_oid, 'commit_oid'),
    revision_id: id(data.revision_id, 'revision_id'),
    path: parseFilePath(data.path),
    plain: optionalFlag(data.plain, 'plain'),
  }
}

function optionalFlag(value: unknown, name: string) {
  if (value !== undefined && typeof value !== 'boolean') throw new Error(`${name} must be a boolean.`)
  return value
}

export function parseLoadDiscussionsInput(input: unknown): LoadDiscussionsInput {
  const data = object(input)
  return {
    ...parseLoadRequestRevisionsInput(data),
    discussion_id: optionalId(data.discussion_id, 'discussion_id'),
    cursor: data.cursor === undefined ? undefined : text(data.cursor, 'cursor', 4096),
    include_carried_line_anchors: optionalFlag(data.include_carried_line_anchors, 'include_carried_line_anchors'),
    include_revision_anchor: optionalFlag(data.include_revision_anchor, 'include_revision_anchor'),
    limit: data.limit === undefined ? undefined : position(data.limit, 'limit', 1, 100),
  }
}

export function parseDiscussionActionInput(input: unknown): RequestDiscussionActionInput {
  const data = object(input)
  return { ...parseRequestParams(data), discussion_id: id(data.discussion_id, 'discussion_id') }
}

export function parseLoadRepliesInput(input: unknown): LoadRepliesInput {
  const data = object(input)
  return {
    ...parseDiscussionActionInput(data),
    before: data.before === undefined ? undefined : position(data.before, 'before'),
    reply: optionalId(data.reply, 'reply'),
  }
}

export function parseLoadDiscussionChangesInput(input: unknown) {
  const data = object(input)
  return { ...parseRequestParams(data), after: position(data.after, 'after') }
}

export function parseMarkDiscussionReadInput(input: unknown): MarkDiscussionReadInput {
  const data = object(input)
  return { ...parseDiscussionActionInput(data), through_position: position(data.through_position, 'through_position') }
}

export function parseCreateDiscussionInput(input: unknown): CreateDiscussionInput {
  const data = object(input)
  const anchor = data.anchor === null ? null : object(data.anchor)
  return {
    ...parseRequestParams(data),
    body_markdown: text(data.body_markdown, 'body_markdown', 64 * 1024),
    client_discussion_id: id(data.client_discussion_id, 'client_discussion_id'),
    anchor: anchor === null ? null : {
      revision_id: id(anchor.revision_id, 'revision_id'),
      commit_oid: anchor.commit_oid === null ? null : id(anchor.commit_oid, 'commit_oid'),
      path: anchor.path === null ? null : parseFilePath(anchor.path),
      lines: anchor.lines === null ? null : parseLineRange(object(anchor.lines)),
    },
  }
}

function parseLineRange(lines: Record<string, unknown>): RequestDiscussionLineRange {
  const side = lines.side
  if (side !== 'old' && side !== 'new') throw new Error('side must be old or new.')
  const start = position(lines.start_line, 'start_line', 1, 0xffff_ffff)
  return {
    side,
    start_line: start,
    end_line: position(lines.end_line, 'end_line', start, 0xffff_ffff),
  }
}

export function parseCreateReplyInput(input: unknown): CreateReplyInput {
  const data = object(input)
  if (typeof data.wait_after_reply !== 'boolean') {
    throw new Error('wait_after_reply must be a boolean.')
  }
  return {
    ...parseDiscussionActionInput(data),
    body_markdown: text(data.body_markdown, 'body_markdown', 64 * 1024),
    client_reply_id: id(data.client_reply_id, 'client_reply_id'),
    reply_to_reply_id: data.reply_to_reply_id === null ? null : id(data.reply_to_reply_id, 'reply_to_reply_id'),
    wait_after_reply: data.wait_after_reply,
  }
}

export function parseUpdateDescriptionInput(input: unknown): UpdateDescriptionInput {
  const data = object(input)
  return {
    ...parseRequestParams(data),
    description_markdown: text(data.description_markdown, 'description_markdown', 256 * 1024, true),
    expected_description_markdown: text(data.expected_description_markdown, 'expected_description_markdown', 256 * 1024, true),
  }
}

export function parsePrepareAttachmentInput(input: unknown): PrepareAttachmentInput {
  const data = object(input)
  const body = {
    declared_media_type: data.declared_media_type,
    filename: data.filename,
    operation_id: data.operation_id,
    sha256: data.sha256,
    size_bytes: data.size_bytes,
    target: data.target,
  }
  return { ...parseRequestParams(data), ...validated('attachment preparation', PrepareRequestAttachmentRequestValidator, body) }
}

export function parseFinishAttachmentInput(input: unknown): FinishAttachmentInput {
  const data = object(input)
  const body = { parts: data.parts, upload_id: data.upload_id }
  return {
    ...parseRequestParams(data),
    attachment_id: id(data.attachment_id, 'attachment_id'),
    ...validated('attachment completion', FinishRequestAttachmentRequestValidator, body),
  }
}

export function parseRetryAttachmentInput(input: unknown): RetryAttachmentInput {
  const data = object(input)
  const body = { operation_id: data.operation_id }
  return {
    ...parseRequestParams(data),
    attachment_id: id(data.attachment_id, 'attachment_id'),
    ...validated('attachment retry', RetryRequestAttachmentRequestValidator, body),
  }
}

export function parseRateRequestInput(input: unknown) {
  const data = object(input)
  return {
    ...parseRequestParams(data),
    score: position(data.score, 'score', 1, 5),
    reason: text(data.reason, 'reason', 1024),
  }
}

export function parseRequestActionInput(input: unknown): RequestActionInput {
  const data = object(input)
  const params = parseRequestParams(data)
  switch (data.action) {
    case 'attach_change':
      return { ...params, action: data.action, name: id(data.name, 'Branch') }
    case 'rename':
      return { ...params, action: data.action, title: text(data.title, 'Title', 256).trim() }
    case 'add_invitee':
    case 'remove_invitee':
      return { ...params, action: data.action, handle: id(data.handle, 'handle') }
    case 'merge': {
      const { expected_head_oid, expected_alternative_revision_ids } = validated('merge', MergeRequestRequestValidator, {
        expected_head_oid: id(data.expected_head_oid, 'expected_head_oid'),
        expected_alternative_revision_ids: data.expected_alternative_revision_ids ?? [],
      })
      return { ...params, action: data.action, expected_head_oid, expected_alternative_revision_ids }
    }
    case 'close':
      return {
        ...params,
        action: data.action,
        ...(data.reason === undefined ? {} : { reason: closeReason(data.reason) }),
        ...(data.named_request === undefined ? {} : { named_request: id(data.named_request, 'named_request') }),
      }
    case 'leave':
    case 'release_work':
    case 'reopen':
    case 'start_work':
    case 'submit':
      return { ...params, action: data.action }
    default:
      throw new Error('Unsupported request action.')
  }
}

const CLOSE_REASONS = {
  completed: true,
  not_planned: true,
  duplicate: true,
} satisfies Record<RequestCloseReason, true>

function closeReason(value: unknown): RequestCloseReason {
  if (typeof value === 'string' && Object.hasOwn(CLOSE_REASONS, value)) {
    return value as RequestCloseReason
  }
  throw new Error('Unsupported close reason.')
}

export function parseApproveRequestChecksInput(input: unknown): ApproveRequestChecksInput {
  return requestValidatedInput(input, 'check approval', ApproveRequestChecksRequestValidator, (data) => ({
    expected_head_oid: id(data.expected_head_oid, 'expected_head_oid'),
  }))
}

export function parseAuthorizeRequestAutoMergeInput(input: unknown): AuthorizeRequestAutoMergeInput {
  return requestValidatedInput(input, 'auto-merge authorization', AuthorizeRequestAutoMergeRequestValidator, (data) => ({
    expected_head_oid: id(data.expected_head_oid, 'expected_head_oid'),
    expected_revision_id: id(data.expected_revision_id, 'expected_revision_id'),
  }))
}

export function parseCancelRequestAutoMergeInput(input: unknown): CancelRequestAutoMergeInput {
  return requestValidatedInput(input, 'auto-merge cancellation', CancelRequestAutoMergeRequestValidator, (data) => ({
    expected_intent_id: id(data.expected_intent_id, 'expected_intent_id'),
  }))
}

function requestValidatedInput<T>(
  input: unknown,
  label: string,
  validator: ApiValidator<T>,
  body: (data: Record<string, unknown>) => unknown,
) {
  const data = object(input)
  const validBody = validated(label, validator, body(data))
  return { ...parseRequestParams(data), ...validBody }
}

function parseRequestComparison(input: unknown): 'request' | 'push' | 'commit' {
  if (input === undefined) return 'request'
  if (input === 'request' || input === 'push' || input === 'commit') return input
  throw new Error('comparison must be request, push or commit.')
}

export function parseLoadRequestChildrenInput(input: unknown) {
  const data = object(input)
  return { ...parseRequestParams(data), cursor: text(data.cursor, 'cursor', 4096) }
}

export type { RequestQueueSection } from './types.generated'

const REQUEST_QUEUE_SECTIONS = [
  'active',
  'unclaimed',
  'set_aside',
  'done',
] as const satisfies readonly RequestQueueSection[]

export type LoadRequestQueueBootstrapInput = RepoParams & {
  search?: string | null
  view?: ViewId | null
}

export type LoadRequestQueueInput = LoadRequestQueueBootstrapInput & {
  cursor?: string | null
  section: RequestQueueSection
}

export function parseLoadRequestQueueInput(input: unknown): LoadRequestQueueInput {
  const data = (input ?? {}) as Record<string, unknown>
  const params = parseRepoParams(data)
  const section = REQUEST_QUEUE_SECTIONS.find((candidate) => candidate === data.section)
  if (!section) {
    throw new Error('Request queue section is invalid.')
  }
  return { ...params, cursor: trimmedOrNull(data.cursor), search: trimmedOrNull(data.search), section, view: optionalViewId(data.view) }
}

export function parseLoadRequestQueueBootstrapInput(input: unknown): LoadRequestQueueBootstrapInput {
  const data = (input ?? {}) as Record<string, unknown>
  return { ...parseRepoParams(data), search: trimmedOrNull(data.search), view: optionalViewId(data.view) }
}

const REQUEST_BACKLOG_WORKING = ['anyone', 'nobody', 'me'] as const satisfies readonly RequestBacklogWorking[]
const REQUEST_BACKLOG_SORTS = ['oldest', 'newest'] as const satisfies readonly RequestBacklogSort[]

export type RequestBacklogQuery = {
  search: string
  working: RequestBacklogWorking
  sort: RequestBacklogSort
}

export type LoadRequestBacklogInput = RepoParams & RequestBacklogQuery & {
  cursor: string | null
  limit: number | null
  view: ViewId | null
}

export function parseRequestBacklogQuery(input: { search?: unknown; working?: unknown; sort?: unknown }): RequestBacklogQuery {
  return {
    search: typeof input.search === 'string' ? input.search.trim() : '',
    working: REQUEST_BACKLOG_WORKING.find((working) => working === input.working) ?? 'anyone',
    sort: REQUEST_BACKLOG_SORTS.find((sort) => sort === input.sort) ?? 'oldest',
  }
}

export function parseLoadRequestBacklogInput(input: unknown): LoadRequestBacklogInput {
  const data = (input ?? {}) as Partial<Record<keyof LoadRequestBacklogInput, unknown>>
  return {
    ...parseRepoParams(data),
    ...parseRequestBacklogQuery(data),
    cursor: trimmedOrNull(data.cursor),
    limit: typeof data.limit === 'number' && Number.isInteger(data.limit) && data.limit > 0 ? data.limit : null,
    view: optionalViewId(data.view),
  }
}

export type RequestAttentionInput = RequestParams & RequestAttentionActionRequest

export function parseRequestAttentionInput(input: unknown): RequestAttentionInput {
  const params = parseRequestParams(input)
  const data = input as RequestAttentionInput
  const body =
    data.action === 'snooze'
      ? {
          action: data.action,
          expected_activity_version: data.expected_activity_version,
          until_unix: data.until_unix,
        }
      : { action: data.action, expected_activity_version: data.expected_activity_version }
  if (!RequestAttentionActionRequestValidator(body)) throw new Error('Request attention action is invalid.')
  return { ...params, ...body }
}
