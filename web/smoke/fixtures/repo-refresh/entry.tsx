import { useState } from 'react'
import { createRoot } from 'react-dom/client'
import { useRepoLiveRefresh } from '../../../src/features/repo-detail/repo-live-refresh'
import { repoSummaryResource } from '../../../src/features/repo-detail/repo-summary-resource'
import { useRepoSummary } from '../../../src/features/repo-detail/use-repo-summary'
import { repoResourceScope } from '../../../src/features/repo-detail/repo-resource-scope'
import { useRequestQueue } from '../../../src/features/requests/workspace/use-request-queue'
import type { RepoLiveState } from '../../../src/api/types'
import { requestQueueIdentity, type LoadRequestQueuePage } from '../../../src/features/requests/workspace/request-queue-cache'

const repo = {
  id: 'owner/repo', owner_handle: 'owner', name: 'repo', description: null,
  website_url: null, git_remote_url: 'https://scope.test/repo.git',
  lifecycle_state: 'Ready', change_version: 7, content_version: 7, open_request_count: 0,
  zones: ['public', 'private'], views: [{ id: 'public', name: 'Public', zones: ['public'], readers: 'anyone' as const }, { id: 'private', name: 'Private', zones: 'all' as const, readers: 'assigned' as const }],
  access: { actor: 'Owner', view: 'private', can_push: true,
    can_change_file_visibility: true, can_manage_members: true, can_delete_repo: true },
} satisfies RepoLiveState['repo']
const server = { ids: [] as string[], missed: [] as { at: number; message: string }[], sinces: [] as number[], synced: [] as number[], summaryFailures: 0, summaryReads: 0, queueReads: 0, connections: 0, streams: new Set<ReadableStreamDefaultController<Uint8Array>>() }
const live = (): RepoLiveState => ({ repo: { ...repo, open_request_count: server.ids.length }, api_url: '', event_stream_url: '/events', clerk_token_template: 'scope', loaded_at_unix_ms: Date.now() })
const repoChange = (kind: unknown, version: number) => `event: repo-change\ndata: ${JSON.stringify({ repo_id: repo.id, incarnation_id: 'repo-i', kind, version })}\n\n`
const summaryIdentity = 'owner/repo'
const summary = async () => {
  server.summaryReads++
  if (server.summaryFailures > 0) {
    server.summaryFailures--
    throw new TypeError('fetch failed')
  }
  return live()
}
const refresh = () => repoSummaryResource.invalidate(summaryIdentity)
const ignoreRejection = () => {}
const originalFetch = window.fetch
window.fetch = async (input, init) => {
  if (typeof input !== 'string' || !input.startsWith('/events?since=')) return originalFetch(input, init)
  server.connections++
  const since = Number(new URL(input, location.href).searchParams.get('since'))
  server.sinces.push(since)
  return new Response(new ReadableStream({ start(controller) {
    server.streams.add(controller)
    for (const missed of server.missed.splice(0)) {
      if (missed.at >= since - 5_000) controller.enqueue(new TextEncoder().encode(missed.message))
    }
    const through = Date.now()
    server.synced.push(through)
    controller.enqueue(new TextEncoder().encode(repoChange({ Synced: { through_unix_ms: through } }, 0)))
    init?.signal?.addEventListener('abort', () => { if (server.streams.delete(controller)) controller.close() }, { once: true })
  } }), { headers: { 'content-type': 'text/event-stream' } })
}
const load: LoadRequestQueuePage = async section => {
  server.queueReads++
  return { requests: section === 'active' ? server.ids.map(id => ({ request: { id } })) as never[] : [], next_cursor: null, next_attention_at_unix: null }
}
function Queue({ current }: { current: RepoLiveState }) {
  const scope = repoResourceScope(current.repo, 'viewer')
  const queue = useRequestQueue(scope, requestQueueIdentity(scope, current.repo.access.view), String(current.repo.change_version), load)
  return <ul aria-label="Request queue">{queue.value?.pages.active.requests.map(item => <li key={item.request.id}>{item.request.id}</li>)}</ul>
}
function App() {
  const current = useRepoSummary({ identity: summaryIdentity, load: summary, onRejected: ignoreRejection })
  const [visible, setVisible] = useState(true)
  useRepoLiveRefresh(current)
  Object.assign(window, { fixture: {
    server, refresh,
    navigate: () => setVisible(value => !value),
    unmount: () => root.unmount(),
    submit: (ids: string[]) => {
      server.ids = ids
      if (server.streams.size === 0) server.missed.push({ at: Date.now(), message: repoChange({ RepositoryChanged: { reason: 'request-submitted' } }, repo.change_version) })
    },
    advanceVersion: () => { repo.change_version++ },
    interrupt: () => { for (const stream of server.streams) stream.close(); server.streams.clear() },
    lag: () => { for (const stream of server.streams) stream.enqueue(new TextEncoder().encode(repoChange('Lagged', 0))) },
  } })
  if (!current) return null
  return <main><h1>Requests <span data-count>{current.repo.open_request_count}</span></h1><button onClick={() => setVisible(value => !value)}>Navigate</button>{visible && <Queue current={current} />}</main>
}
const root = createRoot(document.getElementById('root')!)
root.render(<App />)
