import type { RepoParams } from '@/api/types'
import type { RepoSummaryResponse } from '@/api/types.generated'
import { DiffStatSummary } from '@/components/diff-stat'
import { NavigationSearch } from '@/components/navigation-search'
import { historyEntryKindLabel } from '@/features/history/history-row-labels'
import { RelativeTimestamp } from '@/components/timestamp'
import { Button } from '@/components/ui/button'
import { Select } from '@/components/ui/select'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { diffStatWithChanges } from '@/lib/diff-stat'
import { resourceErrorMessage, useCachedResource } from '@/lib/use-cached-resource'
import { cn } from '@/lib/utils'
import { loadRepoContent } from '@/routes/-repo-code-actions'
import { useAuth } from '@clerk/tanstack-react-start'
import { Link, useLocation, useSearch } from '@tanstack/react-router'
import { Eye, File, GitBranch, GitPullRequest, History, MessageCircleQuestion } from 'lucide-react'
import { useCallback, useEffect, useId, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from 'react'
import { repoContentResource } from '../repo-detail/repo-content-cache'
import {
  parseRepositoryVersionSearch,
  repositoryVersion,
  repositoryVersionSearch,
} from '../repo-detail/repository-version'
import { repoCodeCacheKeys, repoCodeRefreshVersion } from '../repo-detail/use-repo-code-resources'
import { useViewingAs } from '../repo-detail/use-viewing-as'
import { requestBacklogSource } from '../requests/backlog/request-backlog-model'
import { actorHandle } from '../requests/detail/request-actor'
import {
  isCodeUpdate,
  repositorySearchFeed,
  repositorySearchIncludesAsks,
  repositorySearchGroups,
  type RepositorySearchFilter,
  type RepositorySearchRow,
} from './repository-search-model'
import { REPOSITORY_SEARCH_INPUT_ID, useRepositorySearch } from './repository-search-context'
import { useRepositorySearchResults } from './use-repository-search-results'
import { useRepoScope } from '../repo-detail/repo-layout-context'

const FILTERS: { label: string; value: RepositorySearchFilter }[] = [
  { label: 'All', value: 'all' },
  { label: 'Requests', value: 'requests' },
  { label: 'Asks', value: 'asks' },
  { label: 'Pushes & merges', value: 'updates' },
  { label: 'Visibility', value: 'visibility' },
  { label: 'Files', value: 'files' },
]
const EMPTY_SEARCH_RESULTS = { asks: [], asksTotal: 0, history: [], requests: [] }
const SEARCH_DELAY_MS = 200
const PAGE_SEARCH_ROUTE = /\/(?:updates\/|requests\/[^/]+\/changes(?:\/|$))/

export function RepositorySearch({ params, repo }: { params: RepoParams; repo: RepoSummaryResponse }) {
  const { view } = useViewingAs()
  const pathname = useLocation({ select: (location) => location.pathname })
  const routeSearch = useSearch({ strict: false })
  const [, , section, requestId] = pathname.split('/').filter(Boolean)
  const browsingCode = section === 'code'
  const { isSignedIn } = useAuth()
  const hasRequestFilter = section === 'requests' && (requestId !== undefined || isSignedIn === true || repo.access.actor !== 'Public' || repo.lifecycle_state !== 'Ready')
  const version = useMemo(
    () => repositoryVersion(parseRepositoryVersionSearch(routeSearch)),
    [routeSearch],
  )
  const [open, setOpen] = useState(false)
  const [settledQuery, setSettledQuery] = useState('')
  const { filter, setFilter, query, setQuery } = useRepositorySearch()
  const [activeIndex, setActiveIndex] = useState(0)
  const [more, setMore] = useState<{ error: string | null; loading: boolean }>({ error: null, loading: false })
  const rootRef = useRef<HTMLDivElement>(null)
  const listRef = useRef<HTMLDivElement>(null)
  const listId = useId()
  const scope = useRepoScope(repo)
  const search = query.trim()

  useEffect(() => {
    const timer = setTimeout(() => setSettledQuery(search), SEARCH_DELAY_MS)
    return () => clearTimeout(timer)
  }, [search])

  const feed = repositorySearchFeed(filter)
  const found = useRepositorySearchResults({
    asks: repositorySearchIncludesAsks(filter, settledQuery),
    enabled: open,
    feed,
    params,
    query: settledQuery,
    repo,
    scope,
    view,
  })
  const { owner, repo: repoName } = params
  const loadFiles = useCallback(
    (signal: AbortSignal) => loadRepoContent({
      data: { owner, repo: repoName, view, ...repositoryVersionSearch(version) },
      signal,
    }),
    [owner, repoName, version, view],
  )
  const files = useCachedResource({
    enabled: open && repo.lifecycle_state === 'Ready',
    fallbackError: 'Repository files are unavailable.',
    identity: repoCodeCacheKeys(repo, scope, view, null, version).contentIdentity,
    load: loadFiles,
    resource: repoContentResource,
    version: repoCodeRefreshVersion(repo, version),
  })
  const queryPending = search !== settledQuery
  const groups = useMemo(() => repositorySearchGroups({
    files: files.value?.files ?? [],
    filter,
    query: search,
    results: queryPending ? EMPTY_SEARCH_RESULTS : found.results,
    version,
  }), [files.value, filter, found.results, queryPending, search, version])
  const rows = groups.flatMap((group) => group.rows)
  const active = Math.min(activeIndex, Math.max(0, rows.length - 1))
  const activeRow = rows[active]

  useEffect(() => {
    listRef.current?.querySelector('[data-active="true"]')?.scrollIntoView({ block: 'nearest' })
  }, [active])

  function changeFilter(value: string) {
    const option = FILTERS.find((item) => item.value === value)
    if (!option) return
    setFilter(option.value)
    setActiveIndex(0)
  }

  function close() {
    setOpen(false)
    setActiveIndex(0)
  }

  function navigateToResult() {
    rootRef.current?.querySelector<HTMLElement>(':focus')?.blur()
    close()
  }

  function onKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (!rows.length) return
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault()
      setActiveIndex((active + (event.key === 'ArrowDown' ? 1 : -1) + rows.length) % rows.length)
    } else if (event.key === 'Enter') {
      event.preventDefault()
      if (queryPending && activeRow?.kind !== 'file') return
      listRef.current?.querySelector<HTMLElement>('[data-active="true"]')?.click()
    }
  }

  const settled = found.loaded && !queryPending
  const failure = found.failure ?? (files.error ? files : null)
  const pagingRequests = filter === 'requests'
  const pagingAsks = filter === 'asks'
  const canLoadMore = !queryPending && (pagingRequests
    ? found.hasMoreRequests
    : pagingAsks ? found.hasMoreAsks : feed !== 'all' && found.hasMoreHistory)

  async function loadMore() {
    setMore({ error: null, loading: true })
    try {
      if (pagingRequests) await found.loadMoreRequests()
      else if (pagingAsks) await found.loadMoreAsks()
      else await found.loadOlderHistory()
      setMore({ error: null, loading: false })
    } catch (error) {
      setMore({
        error: resourceErrorMessage(
          error,
          pagingRequests ? 'More requests are unavailable.' : pagingAsks ? 'More asks are unavailable.' : 'Older history is unavailable.',
        ),
        loading: false,
      })
    }
  }

  return (
    <div
      className="relative min-w-0"
      onBlur={(event) => {
        if (!rootRef.current?.contains(event.relatedTarget)) close()
      }}
      ref={rootRef}
    >
      <NavigationSearch
        clearLabel="Clear search"
        input={{
          'aria-activedescendant': open && activeRow ? `${listId}-${activeRow.id}` : undefined,
          'aria-autocomplete': 'list',
          'aria-controls': listId,
          'aria-expanded': open,
          id: REPOSITORY_SEARCH_INPUT_ID,
          onClick: () => setOpen(true),
          onFocus: () => setOpen(true),
          role: 'combobox',
        }}
        label="Search requests, history and files"
        onChange={(value) => {
          setQuery(value)
          setActiveIndex(0)
          setOpen(true)
        }}
        onEscape={close}
        onKeyDown={onKeyDown}
        onOpen={() => setOpen(true)}
        placeholder="Search repository"
        shortcut={!hasRequestFilter && !PAGE_SEARCH_ROUTE.test(pathname)}
        value={query}
      />
      {open && (
        <div className="absolute right-0 top-full z-50 mt-1.5 w-full min-[896px]:w-[34rem] overflow-hidden rounded-lg border border-border bg-popover text-popover-foreground shadow-[var(--shadow-pop)]">
          <div className="@container p-2">
            <Select aria-label="Search filter" className="w-full @[29rem]:hidden" onChange={(event) => changeFilter(event.target.value)} value={filter}>
              {FILTERS.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
            </Select>
            <ToggleGroup
              className="hidden w-full justify-between @[29rem]:inline-flex [&_button]:grow [&_button]:px-2"
              aria-label="Search filter"
              onValueChange={changeFilter}
              type="single"
              value={filter}
            >
              {FILTERS.map((option) => (
                <ToggleGroupItem key={option.value} value={option.value}>{option.label}</ToggleGroupItem>
              ))}
            </ToggleGroup>
          </div>
          <div
            aria-label="Search results"
            className="max-h-[min(30rem,60dvh)] overflow-y-auto border-t border-border"
            id={listId}
            ref={listRef}
            role="listbox"
          >
            {groups.map((group) => (
              <div aria-labelledby={`${listId}-${group.id}`} key={group.id} role="group">
                <div
                  className="flex justify-between px-3 pt-2 pb-1 text-xs font-semibold text-muted-foreground"
                  id={`${listId}-${group.id}`}
                >
                  <span>{group.label}</span>
                  {search ? <span className="font-normal tabular-nums">{group.total}</span> : null}
                </div>
                {group.rows.map((row) => {
                  const rowActive = activeRow?.id === row.id
                  return (
                    <SearchRow
                      active={rowActive}
                      browsingCode={browsingCode}
                      file={typeof routeSearch.file === 'string' ? routeSearch.file : undefined}
                      id={`${listId}-${row.id}`}
                      key={row.id}
                      onNavigate={navigateToResult}
                      onPoint={() => setActiveIndex(rows.indexOf(row))}
                      params={params}
                      row={row}
                      version={repositoryVersionSearch(version)}
                    />
                  )
                })}
              </div>
            ))}
            {failure ? (
              <div className="flex items-center justify-between gap-3 px-3 py-3 text-xs text-danger-strong" role="alert">
                <span>{failure.error}</span>
                <Button onClick={failure.retry} size="sm" type="button" variant="secondary">Retry</Button>
              </div>
            ) : !groups.length && (
              <output className="block px-3 py-4 text-xs text-muted-foreground">
                {settled ? 'No matches.' : 'Searching…'}
              </output>
            )}
            {canLoadMore && (
              <div className="flex items-center gap-3 px-3 py-2 text-xs">
                <Button disabled={more.loading} onClick={() => void loadMore()} size="sm" type="button" variant="secondary">
                  {pagingRequests || pagingAsks ? 'Load more' : 'Load older'}
                </Button>
                {more.error && <span className="text-danger-strong" role="alert">{more.error}</span>}
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  )
}

function SearchRow({
  active,
  browsingCode,
  file,
  id,
  onNavigate,
  onPoint,
  params,
  row,
  version,
}: {
  active: boolean
  browsingCode: boolean
  file: string | undefined
  id: string
  onNavigate: () => void
  onPoint: () => void
  params: RepoParams
  row: RepositorySearchRow
  version: ReturnType<typeof repositoryVersionSearch>
}) {
  const shared = {
    'aria-selected': active,
    className: cn(
      'grid grid-cols-[1rem_minmax(0,1fr)_auto] items-start gap-x-2 px-3 py-1.5 text-[13px] leading-[18px] hover:bg-muted',
      active && 'bg-muted',
    ),
    'data-active': active,
    id,
    onClick: onNavigate,
    onMouseDown: (event: { preventDefault: () => void }) => event.preventDefault(),
    onMouseMove: onPoint,
    role: 'option',
  }
  if (row.kind === 'main') {
    return (
      <Link {...shared} params={params} search={{ file }} to="/$owner/$repo/code">
        <RowBody icon={<GitBranch />} title="main">Latest code on main</RowBody>
      </Link>
    )
  }
  if (row.kind === 'request') {
    const { author, request } = row.item
    const changes = diffStatWithChanges(request.diff_stat)
    const body = (
      <RowBody
        icon={request.change ? <GitPullRequest /> : <MessageCircleQuestion />}
        meta={changes ? <DiffStatSummary detail="exact" stat={changes} /> : undefined}
        title={request.title}
      >
        <span className="font-mono">{request.handle}</span> · {actorHandle(author)}
      </RowBody>
    )
    return browsingCode && request.change ? (
      <Link {...shared} params={params} search={{ file, request: request.id }} to="/$owner/$repo/code">
        {body}
      </Link>
    ) : (
      <Link {...shared} params={{ ...params, requestId: request.id }} to="/$owner/$repo/requests/$requestId">
        {body}
      </Link>
    )
  }
  if (row.kind === 'ask') {
    const { item } = row
    return (
      <Link {...shared} params={{ ...params, requestId: item.id }} to="/$owner/$repo/requests/$requestId">
        <RowBody icon={<MessageCircleQuestion />} title={item.title}>
          {requestBacklogSource(item)}
          {item.worker ? ` · working: ${item.worker.handle}` : ''}
        </RowBody>
      </Link>
    )
  }
  if (row.kind === 'file') {
    const start = row.path.lastIndexOf('/') + 1
    return (
      <Link {...shared} params={params} search={{ ...version, file: row.path }} to="/$owner/$repo/code">
        <File aria-hidden="true" className="mt-0.5 size-3.5 text-muted-foreground" />
        <span className="col-span-2 font-mono text-xs wrap-anywhere">
          <span className="text-muted-foreground">{row.path.slice(0, start)}</span>{row.path.slice(start)}
        </span>
      </Link>
    )
  }
  const { entry } = row
  const [firstLine = ''] = entry.message.split('\n', 1)
  const title = firstLine === '' ? 'Repository updated' : firstLine
  const body = (
    <RowBody icon={isCodeUpdate(entry) ? <History /> : <Eye />} title={title}>
      {historyEntryKindLabel(entry.kind)}
      {entry.author ? ` · ${entry.author}` : ''}
      {entry.occurred_at_unix !== null && <> · <RelativeTimestamp value={entry.occurred_at_unix} /></>}
    </RowBody>
  )
  return browsingCode && isCodeUpdate(entry) ? (
    <Link {...shared} params={params} search={{ file, update: entry.source_id }} to="/$owner/$repo/code">
      {body}
    </Link>
  ) : (
    <Link {...shared} params={{ ...params, entryId: entry.source_id }} search={{}} to="/$owner/$repo/updates/$entryId">
      {body}
    </Link>
  )
}

function RowBody({
  children,
  icon,
  meta,
  title,
}: {
  children?: ReactNode
  icon: ReactNode
  meta?: ReactNode
  title: string
}) {
  return (
    <>
      <span aria-hidden="true" className="mt-0.5 text-muted-foreground [&_svg]:size-3.5">{icon}</span>
      <span className="min-w-0 truncate font-medium" title={title}>{title}</span>
      {meta ? <span className="text-xs">{meta}</span> : <span />}
      {children && <span className="col-start-2 col-end-4 min-w-0 truncate text-xs text-muted-foreground">{children}</span>}
    </>
  )
}
