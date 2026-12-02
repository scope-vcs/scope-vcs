import type {
  RequestAskOriginResponse,
  RequestAskResponse,
  RequestAskerResponse,
  RequestDetailResponse,
  RequestResolutionRollupResponse,
} from '@/api/types.generated'

export type RequestChangeCommands = {
  attach: string | null
  resolve: string
}

export type RequestResolutionProgress = RequestResolutionRollupResponse & {
  label: string
}

export type RequestDetailSections = {
  changes: boolean
  checks: boolean
  changeCommands: RequestChangeCommands | null
  resolution: RequestResolutionProgress | null
}

export function requestChangeCommands(
  ask: Pick<RequestAskResponse, 'handle' | 'suggested_branch_name'>,
  canAttach = true,
): RequestChangeCommands {
  const start = `scope request start ${ask.suggested_branch_name}`
  return {
    attach: canAttach ? `${start} --for ${ask.handle}` : null,
    resolve: `${start} --resolves ${ask.handle}`,
  }
}

export function requestResolutionProgress(
  rollup: RequestResolutionRollupResponse,
): RequestResolutionProgress | null {
  if (rollup.total === 0) return null
  return {
    ...rollup,
    label: `${rollup.merged} of ${rollup.total} resolving ${rollup.total === 1 ? 'request' : 'requests'} merged`,
  }
}

export function requestDetailSections(
  detail: Pick<RequestDetailResponse, 'request' | 'resolution_rollup'>,
): RequestDetailSections {
  const { request } = detail
  const readsChange = request.change !== null && request.permissions.can_read_change
  const openAsk = request.ask !== null && request.state !== 'Closed' && request.state !== 'Merged'
  const canAttach = request.change === null && request.permissions.can_attach_change
  return {
    changes: readsChange,
    checks: readsChange && request.closed_at_unix === null,
    changeCommands: openAsk && request.ask ? requestChangeCommands(request.ask, canAttach) : null,
    resolution: requestResolutionProgress(detail.resolution_rollup),
  }
}

export function requestAskerName(asker: RequestAskerResponse) {
  return asker.kind === 'user' ? asker.user.handle : asker.account.login
}

export function requestAskOriginLabel(origin: RequestAskOriginResponse) {
  return origin.kind === 'github_issue' ? `GitHub #${origin.github_issue_number}` : null
}
