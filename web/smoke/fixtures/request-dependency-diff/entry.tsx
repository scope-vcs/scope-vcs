import type { ReadableRepoSummary, RepoLiveState } from '@/api/types'
import type { RequestChecksResponse, RequestSummaryResponse } from '@/api/types.generated'
import { RepoLayoutProvider, useRepoLayout } from '@/features/repo-detail/repo-layout-context'
import {
  RepositoryRequestDependencyDiffPanel,
  RepositoryRequestDependencyDiffTrigger,
  useRepositoryRequestDependencyDiff,
} from '@/features/repo-detail/repository-request-dependency-diff'
import { RequestChecksSection } from '@/features/requests/checks/request-checks-section'
import { createRootRoute, createRoute, createRouter, Outlet, RouterProvider } from '@tanstack/react-router'
import { useState } from 'react'
import { createRoot } from 'react-dom/client'
import '../shared/styles.css'

const live = {
  repo: {
    id: 'dev/demo',
    owner_handle: 'dev',
    name: 'demo',
    lifecycle_state: 'Ready',
    content_version: 3,
    zones: ['public', 'private'],
    views: [
      { id: 'public', name: 'Public', zones: ['public'], readers: 'anyone' as const },
      { id: 'private', name: 'Private', zones: 'all' as const, readers: 'assigned' as const },
    ],
    access: { actor: 'Owner', view: 'private' },
  },
} as RepoLiveState

const passedChecks: RequestChecksResponse = {
  can_approve: false,
  changes_github_workflows: false,
  checks: [{
    conclusion: 'success',
    details_url: 'https://github.com/dev/demo/actions/runs/1/job/1',
    name: 'validate',
    run: { job_id: '1', run_id: '100', workflow_name: 'CI' },
    status: 'completed',
  }],
  github_pull_request: { error: null, number: 12, state: 'open', url: 'https://github.com/dev/demo/pull/12' },
  github_push: { branch: 'scope/requests/req_1', error: null, state: 'sent' },
  head_oid: 'b'.repeat(40),
  message: null,
  private_request_on_public_github: false,
  request_id: 'req_1',
  review_bots: [
    { login: 'chatgpt-codex-connector[bot]', required: false, state: 'not_started' },
    { login: 'greptile-apps[bot]', required: true, state: 'not_started' },
  ],
  review_bots_enforced: true,
  state: 'started',
}

function makeRequest(id: string, headOid: string): RequestSummaryResponse {
  return {
    change: {
      base_version: 'v1',
      head_oid: headOid,
    },
    id,
    permissions: { can_read_change: true },
  } as RequestSummaryResponse
}

function RequestPage() {
  const repo = useRepoLayout().repo as ReadableRepoSummary
  const [showChecks, setShowChecks] = useState(true)
  const [request, setRequest] = useState(() => makeRequest('req_1', 'b'.repeat(40)))
  const params = { owner: 'dev', repo: 'demo' }
  const dependencyDiff = useRepositoryRequestDependencyDiff({
    params,
    repo,
    request,
    viewerId: 'owner',
  })
  Object.assign(window, {
    setMode: (mode: 'edges' | 'crossings' | 'failed', requestId = request.id) => {
      window.dependencyDiffMode = mode
      setRequest(makeRequest(requestId, `${mode}-${Date.now()}`))
    },
    setShowChecks,
  })
  return (
    <main className="mx-auto max-w-4xl">
      <header className="request-detail-header px-(--app-inset) pb-2 pt-3 min-[701px]:pt-6">
        <h1 className="text-[28px] font-semibold leading-[1.15]">Align request dependency diff</h1>
      </header>
      <RequestChecksSection
        checks={showChecks ? passedChecks : null}
        error={null}
        extraItem={dependencyDiff ? <RepositoryRequestDependencyDiffTrigger diff={dependencyDiff} /> : null}
        extraPanel={dependencyDiff ? <RepositoryRequestDependencyDiffPanel diff={dependencyDiff} /> : null}
        params={params}
      />
      <div className="min-w-0 pt-4">
        <section className="px-(--app-inset) pb-6">
          <p className="text-sm leading-6">The dependency diff row aligns with checks and description.</p>
        </section>
      </div>
    </main>
  )
}

const root = createRootRoute({ component: Outlet })
const routeTree = root.addChildren([
  createRoute({ getParentRoute: () => root, path: '/', component: RequestPage }),
  createRoute({ getParentRoute: () => root, path: '$owner/$repo/runs/$runId', component: () => <h1>Run</h1> }),
])

createRoot(document.getElementById('root')!).render(
  <RepoLayoutProvider live={live} subscribe={() => () => {}} summaryIdentity="fixture">
    <RouterProvider router={createRouter({ routeTree })} />
  </RepoLayoutProvider>,
)
