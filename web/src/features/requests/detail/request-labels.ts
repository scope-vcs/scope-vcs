import type { BadgeVariant } from '@/components/ui/badge'
import type { RepoViews } from '../../../api/repo-views'
import { shortOid } from '../../../lib/short-oid'
import type {
  RequestCheckEvaluationState,
  RequestChecksResponse,
  RequestCloseReason,
  RequestEventResponse,
  RequestListItemResponse,
  RequestMergeabilityStatus,
  RequestState,
  RequestSummaryResponse,
  RequestEventKind,
} from '@/api/types.generated'
import { autoMergeStopReasonText } from '../checks/request-auto-merge-model'

const EVENT_LABELS = {
  Started: 'Started',
  Submitted: 'Submitted',
  RevisionPushed: 'Revision pushed',
  BaseRetargeted: 'Parent landed',
  Merged: 'Merged',
  Closed: 'Closed',
  Reopened: 'Reopened',
  IdentityEdited: 'Request edited',
  WorkStarted: 'Work started',
  WorkReleased: 'Work released',
  ChangeAttached: 'Branch added',
  DiscussionResolved: 'Discussion resolved',
  DiscussionReopened: 'Discussion reopened',
  AutoMergeEnabled: 'Auto-merge enabled',
  AutoMergeCancelled: 'Auto-merge canceled',
  AutoMergeStopped: 'Auto-merge stopped',
  AutoMergeFulfilled: 'Merged automatically',
} as const satisfies Record<RequestEventKind, string>

const MERGEABILITY = {
  Ready: { label: 'Ready to merge', tone: 'success' },
  NoChangeYet: { label: 'No change yet', tone: 'neutral' },
  Draft: { label: 'Draft', tone: 'neutral' },
  Closed: { label: 'Closed', tone: 'neutral' },
  Merged: { label: 'Merged', tone: 'success' },
  NotMaintainer: { label: 'Maintainer merges', tone: 'outline' },
  RepositoryNotReady: { label: 'Repository not ready', tone: 'warning' },
  MissingRequestBranch: { label: 'Branch missing', tone: 'warning' },
  ChecksNotEvaluated: { label: 'CI status unavailable', tone: 'warning' },
  ChecksAwaitingApproval: { label: 'CI needs permission to run', tone: 'warning' },
  ChecksPending: { label: 'Waiting for CI', tone: 'info' },
  ChecksFailed: { label: 'CI failed', tone: 'danger' },
  ChecksConfigurationError: { label: 'CI needs configuration', tone: 'danger' },
  ReviewsPending: { label: 'Waiting for review bots', tone: 'info' },
  ReviewFindingsOpen: { label: 'Review findings open', tone: 'warning' },
  WaitingForParent: { label: 'Waiting for parent', tone: 'info' },
  ParentRewritten: { label: 'Parent rewritten', tone: 'warning' },
  ParentClosed: { label: 'Parent closed', tone: 'warning' },
  AncestorBlocked: { label: 'Ancestor blocked', tone: 'warning' },
  IntegrationConflict: { label: 'Integration conflict', tone: 'danger' },
  NeedsMainUpdate: { label: 'Update from main required', tone: 'warning' },
} as const satisfies Record<
  RequestSummaryResponse['mergeability']['status'],
  { label: string; tone: BadgeVariant }
>

const CLOSE_REASONS = {
  completed: 'completed',
  not_planned: 'not planned',
  duplicate: 'duplicate',
} as const satisfies Record<RequestCloseReason, string>

export const REQUEST_CLOSE_REASONS = Object.keys(CLOSE_REASONS) as RequestCloseReason[]

export const REQUEST_LINK_WORDS = {
  resolves: 'resolves',
  resolvedBy: 'Resolved by',
  fixedBy: 'fixed by',
  duplicateOf: 'duplicate of',
} as const

export function requestCloseReasonLabel(reason: RequestCloseReason) {
  return CLOSE_REASONS[reason]
}

const CHECK_EVALUATION_NOTES = {
  'no-checks': null,
  'awaiting-approval': 'A maintainer must allow CI to run for this revision.',
  'started': null,
  'configuration-error': null,
} as const satisfies Record<RequestCheckEvaluationState, string | null>

type RequestLabelSource = RequestSummaryResponse | RequestListItemResponse

export function requestAuthorRoleLabel(request: RequestLabelSource) {
  switch (request.author_role) {
    case 'Owner':
      return 'Owner'
    case 'Member':
      return 'Member'
    case 'Public':
      return 'Public contributor'
  }
}

export function requestViewLabel(request: RequestLabelSource, views: Pick<RepoViews, 'name'>) {
  return `${views.name(request.view)} request`
}

export function eventKindLabel(kind: RequestEventKind) {
  return EVENT_LABELS[kind]
}

export function requestStatusLabel(status: RequestMergeabilityStatus) {
  return MERGEABILITY[status].label
}

export function requestStatusPhrase(status: RequestMergeabilityStatus) {
  const label = requestStatusLabel(status)
  return /^[A-Z][a-z]/.test(label) ? label.charAt(0).toLowerCase() + label.slice(1) : label
}

export function requestMergeabilityLabel(request: RequestLabelSource) {
  return requestStatusLabel(request.mergeability.status)
}

export function requestMergeabilityTone(request: RequestLabelSource): BadgeVariant {
  return MERGEABILITY[request.mergeability.status].tone
}

export type RequestOutcome = 'merged' | 'closed'
export type RequestStateMark = RequestOutcome | 'ready' | 'failed' | 'attention' | 'waiting' | 'idle'

export function requestOutcome(state: RequestState | RequestMergeabilityStatus): RequestOutcome | null {
  if (state === 'Merged') return 'merged'
  if (state === 'Closed') return 'closed'
  return null
}

const STATE_MARKS = {
  success: 'ready',
  danger: 'failed',
  warning: 'attention',
  info: 'waiting',
  neutral: 'idle',
  outline: 'idle',
} as const satisfies Record<BadgeVariant, RequestStateMark>

export function requestStatusMark(status: RequestMergeabilityStatus): RequestStateMark {
  return requestOutcome(status) ?? STATE_MARKS[MERGEABILITY[status].tone]
}

export function requestStateMark(request: RequestLabelSource): RequestStateMark {
  return requestStatusMark(request.mergeability.status)
}

export function requestCheckEvaluationNote(checks: RequestChecksResponse) {
  if (checks.state === null) {
    return 'CI status is not available yet.'
  }
  if (checks.message) return checks.message
  if (checks.state === 'configuration-error') {
    return 'The CI configuration for this revision is invalid.'
  }
  return CHECK_EVALUATION_NOTES[checks.state]
}

export function requestChecksWorkflowWarning(checks: RequestChecksResponse) {
  return checks.can_approve && checks.changes_github_workflows
    ? 'This revision changes GitHub workflow files. Allowing CI runs them with your repository’s secrets.'
    : null
}

export function requestPublicChecksNote(checks: RequestChecksResponse) {
  return checks.private_request_on_public_github
    ? 'CI runs publicly, so these changes are public.'
    : null
}

export function requestEventBody(event: RequestEventResponse) {
  const payload = event.payload
  if ('Started' in payload) return 'Initial request identity recorded.'
  if ('Submitted' in payload) return shortOid(payload.Submitted.head_oid)
  if ('RevisionPushed' in payload) {
    const { old_head_oid, new_head_oid, note } = payload.RevisionPushed
    return [
      `${shortOid(old_head_oid)} → ${shortOid(new_head_oid)}`,
      note?.trim() ? note : null,
    ]
      .filter(Boolean)
      .join('\n')
  }
  if ('BaseRetargeted' in payload) return 'The parent landed. This request now targets main with its saved review comparison.'
  if ('Closed' in payload) return shortOid(payload.Closed.head_oid)
  if ('Reopened' in payload) return shortOid(payload.Reopened.head_oid)
  if ('Merged' in payload) {
    const { head_oid, main_oid } = payload.Merged
    return main_oid ? `${shortOid(head_oid)} → ${shortOid(main_oid)}` : shortOid(head_oid)
  }
  if ('IdentityEdited' in payload) {
    return 'The request title or description was updated.'
  }
  if ('WorkStarted' in payload || 'WorkReleased' in payload) return null
  if ('ChangeAttached' in payload) return payload.ChangeAttached.branch_name
  if ('DiscussionResolved' in payload) {
    return discussionText(payload.DiscussionResolved.discussion_id)
  }
  if ('DiscussionReopened' in payload) {
    return discussionText(payload.DiscussionReopened.discussion_id)
  }
  if ('AutoMergeEnabled' in payload) {
    return `Will merge ${shortOid(payload.AutoMergeEnabled.head_oid)} when this revision is ready to merge.`
  }
  if ('AutoMergeCancelled' in payload) {
    return `Canceled auto-merge for ${shortOid(payload.AutoMergeCancelled.head_oid)}.`
  }
  if ('AutoMergeStopped' in payload) {
    const { head_oid, reason } = payload.AutoMergeStopped
    return `Auto-merge stopped for ${shortOid(head_oid)}: ${autoMergeStopReasonText(reason)}.`
  }
  if ('AutoMergeFulfilled' in payload) {
    const { head_oid, main_oid } = payload.AutoMergeFulfilled
    return main_oid ? `${shortOid(head_oid)} → ${shortOid(main_oid)}` : shortOid(head_oid)
  }
  payload satisfies never
  return null
}

function discussionText(discussionId: string) {
  return discussionId ? `Discussion ${discussionId}` : null
}
