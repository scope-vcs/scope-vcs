import { useEffect, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { createRootRoute, createRoute, createRouter, Link, Outlet, RouterProvider, useParams } from '@tanstack/react-router'
import { RepoShell } from '@/components/repo-shell'
import { Popover } from '@/components/ui/popover'
import { RepoLayoutProvider, useRepoLayout } from '@/features/repo-detail/repo-layout-context'
import { repoResourceScope } from '@/features/repo-detail/repo-resource-scope'
import { requestTabMetadata } from '@/features/requests/workspace/request-tab-model'
import { RequestTabStrip } from '@/features/requests/workspace/request-tab-strip'
import { useRequestTabStore, useRequestTabs } from '@/features/requests/workspace/request-tab-store'
import { useAuth } from '@clerk/tanstack-react-start'
import { RepoViewingAsPicker } from '@/features/repo-detail/use-viewing-as'
import { RequestCustomSnoozeDialog } from '@/features/requests/workspace/request-custom-snooze-dialog'
import { RequestWorkspaceSidebar } from '@/features/requests/workspace/request-workspace-sidebar'
import { RequestWorkspaceShell } from '@/features/requests/workspace/request-workspace-shell'
import type { RepoLiveState } from '@/api/types'
import type { RequestQueueItemResponse } from '@/api/types.generated'
import type { RequestQueuePages } from '@/features/requests/workspace/request-list-model'
import { FixtureViewer } from '../shared/clerk'
import '../shared/styles.css'

const titles = [
  'Let an invite have many links and tell each visitor where they stand',
  'Stop unevaluated request heads from merging',
  'Request without available actions',
]
const diffStats = [
  { additions: 2_480, deletions: 41, changed_files: 6 },
  { additions: 0, deletions: 0, changed_files: 3 },
  null,
]
const mergeability = ['ReviewsPending', 'ChecksFailed', 'Ready'] as const
const items = titles.map((title, index) => ({
  request: { id: `request-${index}`, handle: `request-${index}`, title, change: { branch_name: `request-${index}`, base: { kind: 'main', review_base_oid: 'a'.repeat(40) }, base_version: 1, stack_status: 'main', stack_depth: 1, main_ancestor_oid: 'a'.repeat(40), head_oid: 'head', pushed_at_unix: 1 }, diff_stat: diffStats[index], mergeability: { status: mergeability[index], current_main_oid: null, request_head_oid: 'head', reason: null } },
  author: { handle: 'adam' },
  attention: { group: 'needs_you', stack_group: 'needs_you', reason: 'authored', can_set_aside: index < 2 },
  attention_at_unix: Math.floor(Date.now() / 1000) - index * 480,
  next_step: (['review', 'fix_checks', 'merge'] as const)[index],
})) as RequestQueueItemResponse[]
const empty = { requests: [], next_cursor: null, next_attention_at_unix: null }
const pages = { active: { ...empty, requests: items }, unclaimed: empty, set_aside: empty, done: empty }
const subscribe = () => () => {}
const noop = () => {}
const attentionCommands: unknown[] = []
Object.assign(window, { attentionCommands, fixtureItems: items })

function Repository() {
  const { owner, repo } = useParams({ strict: false })
  const [viewer, setViewer] = useState('adam')
  const [actor, setActor] = useState('Owner')
  Object.assign(window, { setViewer, setActor })
  const live = { repo: {
    id: `${owner}/${repo}`, owner_handle: owner, name: repo, lifecycle_state: 'Ready',
    open_request_count: items.length, zones: ['public', 'private'], views: [{ id: 'public', name: 'Public', zones: ['public'], readers: 'anyone' as const }, { id: 'private', name: 'Private', zones: 'all' as const, readers: 'assigned' as const }], access: { actor, view: 'private' },
  } } as RepoLiveState
  return <FixtureViewer value={viewer}>
    <RepoLayoutProvider live={live} subscribe={subscribe} summaryIdentity="fixture">
      <RepoShell params={{ owner: owner!, repo: repo! }} repo={live.repo}><Outlet /></RepoShell>
    </RepoLayoutProvider>
  </FixtureViewer>
}

function Workspace() {
  const { owner, repo, requestId } = useParams({ strict: false })
  const [collapsed, setCollapsed] = useState(false)
  const [focus, setFocus] = useState(false)
  const [queue, setQueue] = useState<{ pages: RequestQueuePages | undefined; maintainer: boolean | null; loading: boolean }>({ pages, maintainer: true, loading: false })
  const [customSnooze, setCustomSnooze] = useState<RequestQueueItemResponse | null>(null)
  const { userId } = useAuth()
  const scope = repoResourceScope(useRepoLayout().repo, userId ?? null)
  const tabStore = useRequestTabStore(scope)
  const { tabs } = useRequestTabs(scope)
  useEffect(() => {
    tabStore?.refresh(items.map(({ request }) => requestTabMetadata(request)), { fillMissingOnly: true })
  }, [tabStore, tabs])
  Object.assign(window, { setQueue })
  return <RequestWorkspaceShell collapsed={collapsed || focus} focus={focus} detailOpenOnMobile={Boolean(requestId)}
    onCollapsedChange={setCollapsed} sidebar={
      <RequestWorkspaceSidebar pages={queue.pages} collapsed={collapsed || focus} onCollapsedChange={setCollapsed}
        loading={queue.loading} skeleton={!queue.pages} error={null} actionError={null}
        maintainer={queue.maintainer} onRetry={noop} onLoadMore={noop}
        onAction={(item, command) => attentionCommands.push({ id: item.request.id, ...command })} onCustomSnooze={setCustomSnooze}
        onPin={(id) => tabStore?.pin(id)} openTabIds={new Set(tabs.map((tab) => tab.id))}
        params={{ owner: owner!, repo: repo! }} pendingId={null} selectedId={requestId}
        focus={focus} onFocusToggle={() => setFocus((value) => !value)} viewingAs={<RepoViewingAsPicker compact />} />
    } tabStrip={<RequestTabStrip params={{ owner: owner!, repo: repo! }} scope={scope} />}>
    <Outlet />
    {customSnooze && <RequestCustomSnoozeDialog onClose={() => setCustomSnooze(null)}
      onSnooze={(until_unix) => attentionCommands.push({ id: customSnooze.request.id, action: 'snooze', until_unix })} />}
  </RequestWorkspaceShell>
}

function Request() {
  const { owner, repo, requestId } = useParams({ strict: false })
  const params = { owner: owner!, repo: repo!, requestId: requestId! }
  return <div className="p-6">
    <h1>{titles[Number(requestId!.split('-').at(-1))]}</h1>
    <nav className="flex gap-4 py-4" aria-label="Request views">
      <Link to="/$owner/$repo/requests/$requestId" params={params}>Discussion</Link>
      <Link to="/$owner/$repo/requests/$requestId/changes" params={params}
        search={{ file: 'src/main.ts', revision: 'revision-1' }} hash="line-12">Changes</Link>
    </nav>
    <Popover label="Fixture details" renderPanel={() => <p>Fixture details panel</p>}
      renderTrigger={(trigger) => <button type="button" {...trigger}>Fixture details</button>} />
    <Outlet />
  </div>
}

const root = createRootRoute({ component: Outlet })
const repository = createRoute({ getParentRoute: () => root, path: '$owner/$repo', component: Repository })
const requests = createRoute({ getParentRoute: () => repository, path: 'requests', component: Workspace })
const request = createRoute({ getParentRoute: () => requests, path: '$requestId', component: Request })
const routeTree = root.addChildren([repository.addChildren([
  createRoute({ getParentRoute: () => repository, path: '/', component: () => <p>Code</p> }),
  createRoute({ getParentRoute: () => repository, path: 'runs', component: () => <h1>Runs</h1> }),
  requests.addChildren([
    createRoute({ getParentRoute: () => requests, path: '/', component: () => <p>Select a request</p> }),
    request.addChildren([
      createRoute({ getParentRoute: () => request, path: '/', component: () => <p>Discussion content</p> }),
      createRoute({ getParentRoute: () => request, path: 'changes', validateSearch: (search) => search,
        component: () => <p>Changes content</p> }),
    ]),
  ]),
])])
const router = createRouter({ routeTree })
Object.assign(window, { navigate: (to: string) => router.navigate({ to }) })
createRoot(document.getElementById('root')!).render(<RouterProvider router={router} />)
