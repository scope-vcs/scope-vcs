import { createRoot } from 'react-dom/client'
import { createRootRoute, createRouter, RouterProvider } from '@tanstack/react-router'
import { useState } from 'react'
import { ChevronDown, SlidersHorizontal } from 'lucide-react'
import { Button } from '@/components/ui/button'
import type { LinkedRequestResponse, RequestAskerResponse, RequestAuthorRecordResponse, RequestChecksResponse, RequestDetailResponse, RequestEventResponse, RequestLinksResponse, RequestResolutionRollupResponse, RequestSummaryResponse } from '@/api/types.generated'
import { RequestChecksSection } from '@/features/requests/checks/request-checks-section'
import { RequestActivityTimeline } from '@/features/requests/detail/request-activity-timeline'
import { RequestDetailHeader } from '@/features/requests/detail/request-detail-header'
import { requestDetailSections } from '@/features/requests/detail/request-detail-model'
import { RequestResolvedBy } from '@/features/requests/detail/request-resolved-by'
import { RequestChangesMenu } from '@/features/requests/changes/request-changes-menu'
import type { RequestActionCommand } from '@/features/requests/detail/request-actions-api'
import { RequestLifecycleActions } from '@/features/requests/detail/request-lifecycle-actions'
import { RequestMoreMenu } from '@/features/requests/detail/request-more-menu'
import '@/features/requests/detail/request-detail.css'
import '../shared/styles.css'

const params = { owner: 'adamblumoff', repo: 'scope-vcs' }
const requestParams = { ...params, requestId: 'request' }
const change = {
  branch_name: 'repository-row-security', head_oid: 'a'.repeat(40), main_ancestor_oid: 'b'.repeat(40),
  base: { kind: 'main', review_base_oid: 'b'.repeat(40) }, base_version: 1,
  stack_status: 'main', stack_depth: 1, pushed_at_unix: 1793707200,
} as const satisfies RequestSummaryResponse['change']
const request = {
  id: 'request', handle: 'repository-row-security', title: 'Enforce repository access', ask: null, change,
  view: 'private', state: 'Open', author_role: 'Member',
  submitted_at_unix: 1793707200, merged_at_unix: null, closed_at_unix: null,
  mergeability: { status: 'ReviewFindingsOpen', reason: 'Review findings remain open.' },
  permissions: { can_merge: true, can_close: true, can_submit: false, can_view_activity: true, can_read_change: true },
} as RequestSummaryResponse
const asked = {
  ...request, handle: 'r-12', title: 'Login times out after 30 seconds on slow connections', state: 'Asked',
  view: 'public', submitted_at_unix: null, author_user_id: null, change: null,
  ask: {
    handle: 'r-12', number: 12,
    origin: { kind: 'github_issue', github_issue_number: 142, source_url: 'https://github.com/adamblumoff/scope-vcs/issues/142' },
    text_markdown: 'Sign-in gives up before the server answers.', asked_at_unix: 1786000000,
    suggested_branch_name: 'login-times-out-after-30-seconds',
  },
  mergeability: { status: 'NoChangeYet', reason: 'request has no change yet' },
  permissions: { can_close: true, can_view_activity: true, can_start_work: true, can_attach_change: true },
} as RequestSummaryResponse
const nativeAsked = {
  ...asked, handle: 'r-3', title: 'Show the open request count on the Requests tab',
  ask: {
    handle: 'r-3', number: 3, origin: { kind: 'native' },
    text_markdown: 'Agents need to see the queue size at a glance.', asked_at_unix: 1786000000,
    suggested_branch_name: 'show-the-open-request-count',
  },
} as RequestSummaryResponse
const NO_LINKS: RequestLinksResponse = { resolves: [], resolved_by: [], close_named: null }
const NO_ROLLUP: RequestResolutionRollupResponse = { total: 0, merged: 0, open: 0 }
const GITHUB_ASKER: RequestAskerResponse = { kind: 'github', account: { github_user_id: 7, login: 'tomasz-k', account_type: 'user', avatar_url: null } }
const linked = (id: string, title: string, status: LinkedRequestResponse['status'] = 'NoChangeYet'): LinkedRequestResponse => ({
  id, handle: id, title, author: { id: `author-${id}`, handle: 'priya' }, status,
})
const check = (conclusion: 'success' | 'failure', name = 'Required PR checks') => ({
  name, status: 'completed', conclusion, details_url: null,
  run: { run_id: '9002', workflow_name: 'PR requirements', job_id: '45' },
} as const)
const bots = (codex: 'commented' | 'not_started', greptile: 'clear' | 'not_started') => [
  { login: 'chatgpt-codex-connector[bot]', required: true, state: codex },
  { login: 'greptile-apps[bot]', required: false, state: greptile },
]
const baseChecks: RequestChecksResponse = {
  request_id: request.id, head_oid: change.head_oid, state: 'started', message: null, can_approve: false,
  changes_github_workflows: false, private_request_on_public_github: true,
  github_push: { state: 'sent', branch: 'scope/requests/request', error: null },
  github_pull_request: { state: 'open', number: 1108, url: 'https://github.com/adamblumoff/scope-vcs/pull/1108', error: null },
  review_bots: bots('commented', 'clear'), review_bots_enforced: true, checks: [check('success')],
}
const failed = {
  request: { ...request, mergeability: { status: 'ChecksFailed', reason: 'Required CI failed.' } },
  checks: { ...baseChecks, checks: [check('failure')], review_bots: bots('not_started', 'not_started') },
  canEnable: false,
} satisfies { request: RequestSummaryResponse; checks: RequestChecksResponse; canEnable: boolean }
const STATES = {
  findings: { request, checks: baseChecks, canEnable: true },
  failed,
  longFailure: {
    ...failed,
    checks: { ...failed.checks, checks: [check('failure', `required_${'web_validation_'.repeat(10)}`)] },
  },
  merged: {
    request: {
      ...request, state: 'Merged', merged_at_unix: 1793880000, mergeability: { status: 'Merged', reason: null },
      permissions: { ...request.permissions, can_merge: false, can_close: false },
    },
    checks: { ...baseChecks, review_bots: bots('not_started', 'not_started') },
    canEnable: false,
  },
  asked: { request: asked, checks: baseChecks, canEnable: false },
  working: {
    request: {
      ...asked, author_user_id: 'author',
      permissions: { ...asked.permissions, can_start_work: false, can_release_work: true },
    },
    checks: baseChecks,
    canEnable: false,
  },
  declined: {
    request: {
      ...asked, state: 'Closed', closed_at_unix: 1793880000, close_reason: 'not_planned',
      mergeability: { status: 'Closed', reason: null }, permissions: { can_view_activity: true },
    },
    checks: baseChecks,
    canEnable: false,
  },
  reopenable: {
    request: {
      ...request, state: 'Closed', closed_at_unix: 1793880000,
      mergeability: { status: 'Closed', reason: null },
      permissions: { can_view_activity: true, can_read_change: true, can_reopen: true },
    },
    checks: baseChecks,
    canEnable: false,
  },
  duplicate: {
    request: {
      ...asked, state: 'Closed', closed_at_unix: 1793880000, close_reason: 'duplicate',
      mergeability: { status: 'Closed', reason: null }, permissions: { can_view_activity: true },
    },
    checks: baseChecks,
    canEnable: false,
    links: { ...NO_LINKS, close_named: linked('req_billing', 'Dark mode for the billing page') },
  },
  resolving: {
    request, checks: baseChecks, canEnable: true,
    links: { ...NO_LINKS, resolves: [linked('req_asked', asked.title)] },
  },
  native: {
    request: nativeAsked, checks: baseChecks, canEnable: false,
    asker: { kind: 'user', user: { id: 'devon', handle: 'devon' } },
    links: {
      ...NO_LINKS,
      resolved_by: [
        linked('req_badge', 'Count badge over the Requests tab', 'Merged'),
        linked('req_badge_mobile', 'Count badge in the phone tab bar', 'ChecksPending'),
      ],
    },
    rollup: { total: 2, merged: 1, open: 1 },
  },
} satisfies Record<string, {
  request: RequestSummaryResponse; checks: RequestChecksResponse; canEnable: boolean; links?: RequestLinksResponse
  asker?: RequestAskerResponse; rollup?: RequestResolutionRollupResponse
}>
const activity = { identity: 'header-activity', version: '1', load: async () => ({ events: [], next_cursor: null }) }
const historyEvents = [
  { id: 'event-submitted', position: 1, actor: { id: 'author', handle: 'adamblumoff' }, kind: 'Submitted', payload: { Submitted: { head_oid: 'c'.repeat(40) } }, created_at_unix: 1793872800 },
  { id: 'event-pushed', position: 2, actor: { id: 'author', handle: 'adamblumoff' }, kind: 'RevisionPushed', payload: { RevisionPushed: { old_head_oid: 'c'.repeat(40), new_head_oid: 'a'.repeat(40), note: 'Check access before reading rows' } }, created_at_unix: 1793955600 },
  { id: 'event-auto-merge', position: 3, actor: { id: 'maya', handle: 'maya-maintainer' }, kind: 'AutoMergeEnabled', payload: { AutoMergeEnabled: { intent_id: 'intent', revision_id: 'revision', head_oid: 'a'.repeat(40) } }, created_at_unix: 1793965200 },
] satisfies RequestEventResponse[]
const resolvedEvent = { id: 'event-resolved', position: 4, actor: { id: 'maya', handle: 'maya-maintainer' }, kind: 'DiscussionResolved', payload: { DiscussionResolved: { discussion_id: 'discussion' } }, created_at_unix: 1793965800 } satisfies RequestEventResponse
let failNextHistoryLoad = false
let historyRecovered = false
const loadHistory = async () => {
  if (failNextHistoryLoad) {
    failNextHistoryLoad = false
    historyRecovered = true
    throw new Error('History refresh failed.')
  }
  return historyRecovered
    ? { events: [...historyEvents, resolvedEvent], through_position: 4 }
    : { events: historyEvents, through_position: 3 }
}
const requestedActions: RequestActionCommand[] = []
const actions = {
  error: null,
  pending: null,
  run: async (command: RequestActionCommand) => {
    requestedActions.push(command)
    return true
  },
}
const autoMerge = {
  error: null, pending: null, authorize: async () => true, cancel: async () => true,
  status: {
    can_cancel: false, can_enable: true, head_oid: change.head_oid, intent: null,
    request_id: request.id, revision_id: 'revision', waiting_reason: request.mergeability.reason,
  },
}

function App() {
  const [name, setName] = useState(change.branch_name)
  const [stateName, setStateName] = useState<keyof typeof STATES>('findings')
  const [authorRecord, setAuthorRecord] = useState<RequestAuthorRecordResponse | null>(null)
  const [historyVersion, setHistoryVersion] = useState(1)
  const failNextHistoryRefresh = () => {
    failNextHistoryLoad = true
    setHistoryVersion((version) => version + 1)
  }
  const shown: (typeof STATES)[keyof typeof STATES] & {
    links?: RequestLinksResponse; asker?: RequestAskerResponse; rollup?: RequestResolutionRollupResponse
  } = STATES[stateName]
  const { ask, permissions } = shown.request
  Object.assign(window, { setBranch: setName, setState: setStateName, setAuthorRecord, failNextHistoryRefresh, requestedActions })
  const detail = {
    request: {
      ...shown.request,
      handle: ask ? shown.request.handle : name,
      change: shown.request.change && { ...shown.request.change, branch_name: name },
    },
    author: ask && !shown.request.author_user_id ? null : { id: 'author', handle: 'adamblumoff' },
    asker: ask ? shown.asker ?? GITHUB_ASKER : null,
    author_record: authorRecord, claimer: null,
    closer: shown.request.closed_at_unix === null ? null : { id: 'maya', handle: 'maya-maintainer' },
    links: shown.links ?? NO_LINKS,
    resolution_rollup: shown.rollup ?? NO_ROLLUP,
  } as RequestDetailResponse
  const sections = requestDetailSections(detail)
  return <main>
    <RequestDetailHeader
      checks={shown.checks} params={params}
      detail={detail}
      activity={permissions.can_view_activity ? <RequestActivityTimeline activity={{ identity: 'header-history', load: loadHistory, version: String(historyVersion) }} params={requestParams} /> : null}
      backLink={<a href="#requests">Requests</a>}
      stateActions={
        <RequestLifecycleActions actions={actions} autoMerge={{ ...autoMerge, status: { ...autoMerge.status, can_enable: shown.canEnable } }} request={shown.request} viewerId="viewer"
          className="fixed inset-x-0 bottom-0 z-30 justify-end border-t border-border bg-background px-(--app-inset) py-3 min-[701px]:static min-[701px]:border-0 min-[701px]:p-0" />
      }
      actions={<>
        {sections.changes ? <RequestChangesMenu activity={activity} diffStat={shown.request.closed_at_unix === null ? { additions: 5495, deletions: 2578, changed_files: 203 } : null} params={requestParams} /> : null}
        <Button size="sm" variant="secondary"><SlidersHorizontal />Details<ChevronDown /></Button>
        <RequestMoreMenu actions={actions} changeCommands={sections.changeCommands} disabled={false} params={params} request={shown.request} resolvedBy={[]} />
      </>}
    />
    <RequestResolvedBy params={params} progress={sections.resolution} requests={detail.links.resolved_by} />
    {sections.checks ? <RequestChecksSection checks={shown.checks} error={null} params={params} /> : null}
  </main>
}

const root = createRootRoute({ component: App })
createRoot(document.getElementById('root')!).render(<RouterProvider router={createRouter({ routeTree: root })} />)
