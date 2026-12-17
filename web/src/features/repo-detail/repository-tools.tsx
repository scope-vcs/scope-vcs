import { apiPath } from '@/api/paths'
import type { RepoParams } from '@/api/types'
import { ApiRouteTemplates } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { Popover } from '@/components/ui/popover'
import { useAuth } from '@clerk/tanstack-react-start'
import { Link, useParams, useSearch } from '@tanstack/react-router'
import { ChevronDown, CirclePlay, CodeXml, Download, Ellipsis, ExternalLink, House, Palette } from 'lucide-react'
import { useState } from 'react'
import { RepoCloneCommands } from './repo-clone-dropdown'
import { useRepoLayout, useRepoViews } from './repo-layout-context'
import { useViewingAs } from './use-viewing-as'
import { viewingAsSearch } from './viewing-as'

export function RepositoryTools({ params }: { params: RepoParams }) {
  return (
    <Popover
      align="auto"
      className="p-1"
      label="Repository tools"
      renderPanel={(close) => <RepositoryToolsPanel close={close} params={params} />}
      renderTrigger={(props) => (
        <Button {...props} aria-label="Repository tools" size="icon-sm" title="Repository tools" type="button" variant="ghost">
          <Ellipsis />
        </Button>
      )}
    />
  )
}

const itemClass = 'flex min-h-9 w-full items-center gap-2.5 rounded-sm px-2.5 text-[13px] hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring aria-[current=page]:bg-muted [&_svg]:size-4 [&_svg]:text-muted-foreground'

function RepositoryToolsPanel({ close, params }: { close: () => void; params: RepoParams }) {
  const { api_url, repo } = useRepoLayout()
  const views = useRepoViews()
  const { isSignedIn } = useAuth()
  const { reader, view } = useViewingAs()
  const runId = useParams({ strict: false, select: (params) => params.runId })
  const workflow = useSearch({ strict: false, select: (search) => search.workflow })
  const [clone, setClone] = useState(false)
  const search = viewingAsSearch(view, reader)
  return (
    <div className={clone ? 'w-[min(25rem,calc(100vw-3rem))]' : 'w-44'}>
      <Link activeOptions={{ includeSearch: false }} className={itemClass} onClick={close} params={params} search={search} to="/$owner/$repo/code">
        <CodeXml /> Code
      </Link>
      {repo.access.actor !== 'Public' && (
        <Link
          activeOptions={{ includeSearch: false }}
          className={itemClass}
          hash={runId ? `run-${runId}` : undefined}
          hashScrollIntoView={!runId}
          onClick={close}
          params={params}
          search={runId ? { ...search, workflow } : search}
          to="/$owner/$repo/runs"
        >
          <CirclePlay /> Runs
        </Link>
      )}
      {isSignedIn && <Link className={itemClass} onClick={close} params={params} search={{ ...search, section: 'appearance' }} to="/$owner/$repo/settings">
        <Palette /> Appearance
      </Link>}
      {repo.website_url && (
        <a className={itemClass} href={repo.website_url} onClick={close} rel="noopener noreferrer" target="_blank" title={repo.website_url}>
          <ExternalLink /> Website
        </a>
      )}
      {repo.lifecycle_state === 'Ready' && (
        <>
          {isSignedIn && <Link className={itemClass} onClick={close} params={params} search={{ ...search, preview: 'home' }} to="/$owner/$repo">
            <House /> Preview home
          </Link>}
          <button aria-expanded={clone} className={itemClass} onClick={() => setClone(!clone)} type="button">
            <Download /> Clone <ChevronDown className={clone ? 'ml-auto rotate-180' : 'ml-auto'} />
          </button>
          {clone && (
            <div className="mt-1 border-t px-2.5 py-3">
              <RepoCloneCommands
                cloneRemoteUrl={api_url + apiPath(ApiRouteTemplates.gitRepo, { view, org: params.owner, repo: params.repo })}
                repo={repo}
                view={view}
                viewName={views.name(view)}
              />
            </div>
          )}
        </>
      )}
    </div>
  )
}
