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
  BaseRetargeted: 'Earlier request merged',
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
  NoChangeYet: { label: 'Open ask', tone: 'neutral' },
  Draft: { label: 'Draft', tone: 'neutral' },
  Closed: { label: 'Closed', tone: 'neutral' },
  Merged: { label: 'Merged', tone: 'success' },
  NotMaintainer: { label: 'Awaiting maintainer', tone: 'outline' },
  RepositoryNotReady: { label: 'Repository not ready', tone: 'warning' },
  MissingRequestBranch: { label: 'Branch missing', tone: 'warning' },
  ChecksNotEvaluated: { label: 'CI status unavailable', tone: 'warning' },
  ChecksAwaitingApproval: { label: 'CI needs permission to run', tone: 'warning' },
  ChecksPending: { label: 'Waiting for CI', tone: 'info' },
  ChecksFailed: { label: 'CI failed', tone: 'danger' },
  ChecksConfigurationError: { label: 'CI needs configuration', tone: 'danger' },
  ReviewsPending: { label: 'Waiting for review bots', tone: 'info' },
  ReviewFindingsOpen: { label: 'Review findings open', tone: 'warning' },
  WaitingForParent: { label: 'Waiting for earlier merge', tone: 'info' },
  ParentRewritten: { label: 'Earlier request rewritten', tone: 'warning' },
  ParentClosed: { label: 'Earlier request closed', tone: 'warning' },
  AncestorBlocked: { label: 'Earlier request blocked', tone: 'warning' },
  IntegrationConflict: { label: 'Conflicts with main', tone: 'danger' },
  ConflictsNotChecked: { label: 'Not checked for conflicts yet', tone: 'info' },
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
  resolves: 'Resolves',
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
export type RequestStateMark = RequestOutcome | 'ask' | 'ready' | 'failed' | 'attention' | 'waiting' | 'idle'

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
  if (status === 'NoChangeYet') return 'ask'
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

export function requestChecksWorkflowWarning(checks: Pick<RequestChecksResponse, 'can_approve' | 'changes_github_workflows'>) {
  return checks.can_approve && checks.changes_github_workflows
    ? 'This revision changes GitHub workflow files. Allowing CI runs them with your repository’s secrets.'
    : null
}

export function requestChecksBuildScriptWarning(checks: Pick<RequestChecksResponse, 'can_approve' | 'changes_build_scripts'>) {
  return checks.can_approve && checks.changes_build_scripts
    ? 'This revision changes build or install scripts that CI may run.'
    : null
}

export function requestPublicChecksNote(checks: Pick<RequestChecksResponse, 'private_request_on_public_github'>) {
  return checks.private_request_on_public_github
    ? 'CI runs publicly, so these changes are public.'
    : null
}

type RequestEventDetail = { code: string | null; text: string | null }

const NO_DETAIL: RequestEventDetail = { code: null, text: null }

export function requestEventDetail(event: RequestEventResponse): RequestEventDetail {
  const payload = event.payload
  if ('Submitted' in payload) return { code: shortOid(payload.Submitted.head_oid), text: null }
  if ('RevisionPushed' in payload) {
    const { old_head_oid, new_head_oid, note } = payload.RevisionPushed
    return { code: commitRange(old_head_oid, new_head_oid), text: note?.trim() ? note : null }
  }
  if ('Merged' in payload) return { code: commitRange(payload.Merged.head_oid, payload.Merged.main_oid), text: null }
  if ('AutoMergeFulfilled' in payload) {
    return { code: commitRange(payload.AutoMergeFulfilled.head_oid, payload.AutoMergeFulfilled.main_oid), text: null }
  }
  if ('ChangeAttached' in payload) return { code: payload.ChangeAttached.branch_name, text: null }
  if ('AutoMergeEnabled' in payload) return { code: shortOid(payload.AutoMergeEnabled.head_oid), text: null }
  if ('AutoMergeCancelled' in payload) return { code: shortOid(payload.AutoMergeCancelled.head_oid), text: null }
  if ('AutoMergeStopped' in payload) {
    const { head_oid, reason } = payload.AutoMergeStopped
    return { code: shortOid(head_oid), text: autoMergeStopReasonText(reason) }
  }
  return NO_DETAIL
}

function commitRange(from: string, to: string | null) {
  return to ? `${shortOid(from)} → ${shortOid(to)}` : shortOid(from)
}
