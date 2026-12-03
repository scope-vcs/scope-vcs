import { useState } from 'react'
import { createRoot } from 'react-dom/client'
import { createRootRoute, createRoute, createRouter, Outlet, RouterProvider } from '@tanstack/react-router'
import type { RequestDetailResponse, RequestRevisionListResponse, RequestStackStatus, RequestSummaryResponse } from '@/api/types.generated'
import { discussion } from '@/features/requests/discussion/request-discussion-test-fixtures'
import { RequestStackContext } from '@/features/requests/detail/request-stack-context'
import { RequestChangesWorkbench, type RequestChangesSearch } from '@/features/requests/changes/request-changes-workbench'
import { RequestLifecycleActions } from '@/features/requests/detail/request-lifecycle-actions'
import { RepoLayoutProvider } from '@/features/repo-detail/repo-layout-context'
import type { RepoLiveState } from '@/api/types'
import '../shared/styles.css'

const head = 'b'.repeat(40)
const base = 'a'.repeat(40)
const parentFile = { path: '/src/parent.ts', kind: 'Added', old_oid: null, new_oid: base, old_mode: null, new_mode: '100644', label: 'public', lines: { kind: 'binary' } }
const files = [{ path: '/src/child.ts', kind: 'Added', old_oid: null, new_oid: head, old_mode: null, new_mode: '100644', label: 'private', lines: { kind: 'text', additions: 22, deletions: 4 } }]
const revision = {
  base: { kind: 'request', request_id: 'parent', revision_id: 'parent-revision', head_oid: base }, base_version: 1,
  id: 'child-revision', position: 2, actor: null, old_head_oid: base, new_head_oid: head,
  inspection: 'Complete', created_at_unix: 1,
  commits: [{ oid: head, parent_oids: [base], author: 'adam', message: 'Add child UI', change_count: 1, files_truncated: false, files }],
} as RequestRevisionListResponse['revisions'][number]
const calls: unknown[] = []
const referenceCalls: unknown[] = []

function Stack() {
  const view = new URL(location.href).searchParams.get('view') ?? 'private'
  const isPrivate = view === 'private'
  const visibleFiles = files.map((file) => ({ ...file, label: isPrivate ? 'private' : 'public' }))
  const [opaque, setOpaque] = useState(false)
  const [ancestorCount, setAncestorCount] = useState(1)
  const [childrenError, setChildrenError] = useState<string | null>(null)
  const [stackStatus, setStackStatus] = useState<RequestStackStatus>('waiting_for_parent')
  const [title, setTitle] = useState('Child UI')
  const [search, setSearch] = useState<RequestChangesSearch>({ revision: revision.id })
  Object.assign(window, { setStackStatus, setTitle, setOpaque, setAncestorCount, setChildrenError, calls, referenceCalls })
  const requestBase = revision.base
  const REASONS: Record<RequestStackStatus, string | null> = {
    main: null, waiting_for_parent: 'parent request must land first', parent_extended: 'parent request must land first',
    parent_rewritten: 'parent no longer contains the pinned revision', parent_closed: 'parent request is closed',
    ancestor_blocked: 'an ancestor request is blocked', integration_conflict: 'request integration conflicts with main',
    needs_main_update: 'request must contain the latest view main',
  }
  const status = stackStatus === 'main' ? 'Ready' : stackStatus === 'parent_rewritten' ? 'ParentRewritten'
    : stackStatus === 'parent_closed' ? 'ParentClosed'
    : stackStatus === 'ancestor_blocked' ? 'AncestorBlocked'
    : stackStatus === 'integration_conflict' ? 'IntegrationConflict' : 'WaitingForParent'
  const depth = ancestorCount + 1
  const request = {
    id: 'child', handle: 'child', title, author_role: 'Member', view,
    change: { branch_name: 'child', head_oid: head, main_ancestor_oid: base, stack_status: stackStatus, stack_depth: depth, base_version: 1, base: requestBase, pushed_at_unix: 1 },
    permissions: { can_merge: true, can_submit: false }, mergeability: { status, reason: REASONS[stackStatus] },
  } as RequestSummaryResponse
  const parent = { id: 'parent', handle: 'parent', title: 'Parent foundation', state: 'Open', stack_status: 'main', stack_depth: ancestorCount, current_revision_id: 'current-parent-revision', head_oid: 'c'.repeat(40) }
  const ancestors = opaque ? [] : [
    ...Array.from({ length: Math.max(0, ancestorCount - 1) }, (_, index) => ({
      ...parent, id: `ancestor-${index + 1}`, handle: `ancestor-${index + 1}`, title: `Ancestor layer ${index + 1}`, stack_depth: index + 1,
    })),
    parent,
  ]
  const child = { ...parent, id: 'grandchild', handle: 'grandchild', title: 'Follow-up child', stack_depth: depth + 1 }
  const detail = { request, stack_navigation: { parent: opaque ? { kind: 'unavailable' } : { kind: 'available', request: parent }, ancestors, ancestors_unavailable: opaque, children: { requests: [child], next_cursor: childrenError ? 'child-cursor' : null } } } as RequestDetailResponse
  const mode = search.comparison ?? 'request'
  const revisions = {
    revisions: [{ ...revision, base: requestBase, commits: revision.commits.map((commit) => ({ ...commit, files: isPrivate && mode === 'commit' ? [] : [parentFile, ...visibleFiles], files_truncated: isPrivate && mode === 'commit' })) }], review_revision_id: revision.id, has_earlier_revisions: false,
    comparison: { revision_id: revision.id, mode, base_oid: base, head_oid: head, inspection: 'Complete', files: mode === 'commit' && !isPrivate ? [parentFile, ...visibleFiles] : visibleFiles },
  } as RequestRevisionListResponse
  return <RepoLayoutProvider live={{ repo: { zones: [view], views: [{ id: view, name: view, readers: view === 'public' ? 'anyone' : 'assigned', zones: isPrivate ? 'all' : [view] }] } } as RepoLiveState} subscribe={() => () => {}} summaryIdentity="fixture">
  <>
    <RequestStackContext childrenError={childrenError} detail={detail} onLoadChildren={() => { calls.push({ kind: 'children' }) }} params={{ owner: 'adam', repo: 'demo' }} />
    <div className="p-3">
      <RequestLifecycleActions
        request={request} viewerId="adam"
        actions={{ error: null, pending: null, run: async (command) => { calls.push(command); return false } }}
        autoMerge={{ error: null, pending: null, status: { can_enable: false, can_cancel: false, intent: null, request_id: 'child', revision_id: revision.id, head_oid: head, waiting_reason: status }, authorize: async () => false, cancel: async () => false }}
      />
    </div>
    <RequestChangesWorkbench
      accessScope={`fixture:${view}:adam`} view={view} repoId="repo" params={{ owner: 'adam', repo: 'demo', request_id: 'child' }} revisions={revisions} search={search}
      onSearchChange={setSearch}
      loadDiscussions={async (input) => {
        referenceCalls.push(input)
        return { discussions: [
          discussion('layer-reference', 1, { body_markdown: 'Review the child revision', anchor: { revision_id: revision.id, revision_position: 2, commit_oid: null, path: null } }),
          discussion('commit-reference', 2, { body_markdown: 'Review the child commit', anchor: { revision_id: revision.id, revision_position: 2, commit_oid: head, path: null } }),
        ], next_cursor: null, snapshot_version: 1 }
      }}
      loadDiff={async (input) => {
        calls.push(input)
        return { kind: 'Added', new_mode: '100644', old_mode: null, path: input.path, presentation: { kind: 'empty' } }
      }}
    />
  </>
  </RepoLayoutProvider>
}

const root = createRootRoute({ component: Outlet })
const request = createRoute({ getParentRoute: () => root, path: '/$owner/$repo/requests/$requestId', component: Stack })
const changes = createRoute({ getParentRoute: () => root, path: '/$owner/$repo/requests/$requestId/changes', component: Stack })
const router = createRouter({ routeTree: root.addChildren([request, changes]) })
createRoot(document.getElementById('root')!).render(<RouterProvider router={router} />)
