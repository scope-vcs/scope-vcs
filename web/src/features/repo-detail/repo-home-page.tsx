import type { ReadableRepoSummary, RepoParams } from '@/api/types'
import { CopyableCodeBlock } from '@/components/copyable-code-block'
import { PageContent } from '@/components/page-header'
import { Button } from '@/components/ui/button'
import { useRepositorySearch } from '@/features/repo-search/repository-search-context'
import { loadRepoHome } from '@/routes/-repo-summary-actions'
import { Link } from '@tanstack/react-router'
import { ArrowRight } from 'lucide-react'
import { createElement, useCallback, useState, type ReactNode } from 'react'
import { useCachedResource, useRetryOnReconnect } from '@/lib/use-cached-resource'
import { homeResource } from './repo-appearance-resources'
import { repoResourceKey } from './repo-resource'
import { fetchRepoResource } from './repo-resource-fetch'
import { HomeComponent, Retry } from './home-components'
import { maxHomeBytes, parseHome, type HomeElement } from './home-layout'
import { useRepoScope, useRepoViews } from './repo-layout-context'
import { RepoViewingAsPicker, useViewingAs } from './use-viewing-as'
import { ViewingAsStatus } from './viewing-as-picker'
import './home.css'

type HomeProps = { params: RepoParams; repo: ReadableRepoSummary; preview: boolean }
const standardHome = parseHome('<scope-description/><scope-shortcuts/><scope-requests filter="needs-me"/><scope-updates/><a href="scope:requests">All requests</a><scope-readme/>')

export function RepoHomePage({ params, repo, preview }: HomeProps) {
  const scope = useRepoScope(repo)
  if (repo.lifecycle_state !== 'Ready') {
    return (
      <PageContent>
        <h1 className="page-title">Waiting for the first push</h1>
        {repo.access.actor === 'Owner' ? (
          <div className="mt-4 space-y-4 text-sm">
            <p>Commit your changes and keep the default visibility rules for the first push.</p>
            <CopyableCodeBlock copyLabel="Copy visibility command" value="scope visibility show" />
            <CopyableCodeBlock copyLabel="Copy first push command" value="scope push --main" />
          </div>
        ) : <p className="mt-3 text-sm text-muted-foreground">The owner hasn’t published any files yet.</p>}
      </PageContent>
    )
  }
  return <RepositoryOverview key={JSON.stringify([scope, preview])} params={params} repo={repo} preview={preview} />
}

function RepositoryOverview({ params, repo, preview }: HomeProps) {
  const { options, reader, view } = useViewingAs()
  const views = useRepoViews()
  const scope = useRepoScope(repo)
  const search = useRepositorySearch()
  const [local, setLocal] = useState<ReturnType<typeof parseHome> | null>(null)
  const [standard, setStandard] = useState(false)
  const [error, setError] = useState('')
  const { owner, repo: name } = params
  const shared = reader !== view
  const home = useCachedResource({
    identity: !preview && scope ? repoResourceKey(scope, view) : null,
    resource: homeResource,
    fallbackError: 'Custom home unavailable.',
    load: useCallback(async (signal: AbortSignal) => {
      const result = await loadRepoHome({ data: { owner, repo: name, shared }, signal, fetch: fetchRepoResource })
      if (!result) throw new Error('Home unavailable.')
      return { layout: result.html ? parseHome(result.html) : null }
    }, [owner, name, shared]),
  })
  useRetryOnReconnect(home)
  const layout = preview ? local : home.value?.layout

  async function openPreview(file: File) {
    try {
      if (file.size > maxHomeBytes) throw new Error('Use up to 32 KiB.')
      setLocal(parseHome(await file.text()))
      setError('')
      setStandard(false)
    } catch (reason) {
      setLocal(null)
      setError(reason instanceof Error ? reason.message : 'Could not read layout.')
    }
  }

  const custom = layout && !standard
  function render(node: HomeElement | string, key: number): ReactNode {
    if (typeof node === 'string') return node
    const { tag, destination, style } = node
    if (tag.startsWith('scope-')) return <HomeComponent key={key} node={node} params={params} repo={repo} />
    const children = node.children.map(render)
    if (tag === 'h1') return <h2 key={key} className="home-element home-title" style={style}>{children}</h2>
    if (!destination) return createElement(tag, { key, className: 'home-element', style }, ...children)
    if (!custom) return (
      <Button key={key} asChild size="sm" variant="secondary">
        <Link params={params} to="/$owner/$repo/requests">{children} <ArrowRight /></Link>
      </Button>
    )
    const [kind = '', id] = destination.split('/')
    const props = { className: 'home-element home-link', style, children }
    switch (kind) {
      case 'code': return <Link key={key} {...props} params={params} to="/$owner/$repo/code" />
      case 'requests': return id
        ? <Link key={key} {...props} params={{ ...params, requestId: id }} to="/$owner/$repo/requests/$requestId" />
        : <Link key={key} {...props} params={params} to="/$owner/$repo/requests" />
      case 'updates': return id
        ? <Link key={key} {...props} params={{ ...params, entryId: id }} to="/$owner/$repo/updates/$entryId" />
        : <button key={key} {...props} type="button" onClick={() => search.open('updates')} />
      case 'runs': return shared || repo.access.actor === 'Public' ? null : id
        ? <Link key={key} {...props} params={{ ...params, runId: id }} to="/$owner/$repo/runs/$runId" />
        : <Link key={key} {...props} params={params} to="/$owner/$repo/runs" />
    }
    return null
  }

  return (
    <PageContent>
      <div className="flex items-center justify-between gap-3">
        <h1 className="page-title min-w-0 wrap-anywhere">{repo.name}</h1>
        <div className="flex max-w-[45%] shrink-0 items-center [&>button]:min-w-0 [&>button]:shrink">
          {options.length > 1 ? <RepoViewingAsPicker compact /> : <ViewingAsStatus name={views.name(view)} />}
        </div>
      </div>
      {preview && (
        <div className="my-4 space-y-2 border-y py-4 text-sm">
          <label className="block font-medium">Preview a home on this device
            <input type="file" accept=".html" className="mt-2 block w-full text-xs file:mr-3 file:underline" onChange={event => {
              const file = event.target.files?.[0]
              event.target.value = ''
              if (file) void openPreview(file)
            }} />
          </label>
          {error ? <p role="alert">{error}</p> : <p className="text-muted-foreground">Ask your agent to run <code>scope home components</code> and create index.html. Previews stay on this device. If you publish a shared home, every reader can see its text and links.</p>}
          <Link className="underline" params={params} to="/$owner/$repo">Exit preview</Link>
        </div>
      )}
      {home.error && <Retry message={home.value ? "Couldn’t refresh the saved home." : "Couldn’t load the custom home. Showing the standard home."} retry={home.retry} />}
      {layout && <Button type="button" className="mt-2 -ml-2.5 text-muted-foreground" size="sm" variant="ghost" onClick={() => setStandard(!standard)}>
        {standard ? 'Custom home' : 'Standard home'}
      </Button>}
      <div className={custom ? 'custom-home' : 'standard-home'}>{(custom ? layout : standardHome).map(render)}</div>
    </PageContent>
  )
}
