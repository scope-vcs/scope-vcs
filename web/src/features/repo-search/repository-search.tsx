import type { RepoParams } from '@/api/types'
import type { RepoSummaryResponse } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { isTypingTarget, overlayIsOpen } from '@/lib/keyboard-target'
import { resourceErrorMessage, useCachedResource } from '@/lib/use-cached-resource'
import { useHydrated } from '@/lib/use-hydrated'
import { loadRepoContent } from '@/routes/-repo-code-actions'
import { useAuth } from '@clerk/tanstack-react-start'
import * as Dialog from '@radix-ui/react-dialog'
import { useLocation, useSearch } from '@tanstack/react-router'
import { Search, X } from 'lucide-react'
import { useCallback, useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from 'react'
import { repoContentResource } from '../repo-detail/repo-content-cache'
import { useRepoScope } from '../repo-detail/repo-layout-context'
import { parseRepositoryVersionSearch, repositoryVersion, repositoryVersionSearch } from '../repo-detail/repository-version'
import { repoCodeCacheKeys, repoCodeRefreshVersion } from '../repo-detail/use-repo-code-resources'
import { useViewingAs } from '../repo-detail/use-viewing-as'
import { QUEUE_SEARCH_LIMIT } from '../requests/workspace/use-request-queue'
import { useRepositorySearch } from './repository-search-context'
import { repositorySearchRows } from './repository-search-model'
import { SearchRow } from './repository-search-row'
import { useRepositorySearchResults } from './use-repository-search-results'

const EMPTY_RESULTS = { asks: [], history: [], requests: [] }
const PAGE_SIZE = 30
const PAGE_SEARCH_ROUTE = /\/(?:updates\/|requests\/[^/]+\/changes(?:\/|$))/
const PLACEHOLDERS = {
  all: 'Search files and requests',
  requests: 'Search requests',
  versions: 'Search versions',
  updates: 'Search pushes and merges',
  visibility: 'Search visibility history',
}

type SearchProps = { params: RepoParams; repo: RepoSummaryResponse }

const SEARCH_TRIGGER = 'flex h-11 w-full items-center justify-center gap-2 rounded-md border border-transparent px-2 text-[13px] text-muted-foreground enabled:hover:bg-muted enabled:hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring min-[896px]:h-8 min-[896px]:justify-start min-[896px]:border-border min-[896px]:bg-muted/70 min-[896px]:enabled:hover:border-input'

function SearchTriggerLabel({ mac }: { mac: boolean }) {
  return (
    <>
      <Search aria-hidden className="size-[18px] shrink-0 min-[896px]:size-3.5" />
      <span className="truncate max-[896px]:hidden">Search</span>
      <kbd aria-hidden className="ml-auto shrink-0 rounded-sm bg-background px-1.5 text-xs max-[896px]:hidden pointer-coarse:hidden">{mac ? '⌘K' : 'Ctrl K'}</kbd>
    </>
  )
}

export function RepositorySearchPlaceholder() {
  const mac = useHydrated() && /Mac|iPhone|iPad/.test(navigator.platform)
  return (
    <button aria-label="Search repository" className={SEARCH_TRIGGER} disabled type="button">
      <SearchTriggerLabel mac={mac} />
    </button>
  )
}

export function RepositorySearch({ params, repo }: SearchProps) {
  const { session, open, close } = useRepositorySearch()
  const pathname = useLocation({ select: (location) => location.pathname })
  const [, , section, requestId] = pathname.split('/').filter(Boolean)
  const { isSignedIn } = useAuth()
  const hasRequestFilter = section === 'requests' && (requestId !== undefined || isSignedIn === true || repo.access.actor !== 'Public' || repo.lifecycle_state !== 'Ready')
  const slash = !hasRequestFilter && !PAGE_SEARCH_ROUTE.test(pathname)
  const mac = useHydrated() && /Mac|iPhone|iPad/.test(navigator.platform)
  const input = useRef<HTMLInputElement>(null)
  const previousFocus = useRef<HTMLElement | null>(null)

  useEffect(() => {
    function shortcut(event: globalThis.KeyboardEvent) {
      if (event.defaultPrevented || event.isComposing || event.altKey || event.shiftKey) return
      const editingOnMac = mac && event.ctrlKey && isTypingTarget(event.target)
      const commandK = event.key.toLowerCase() === 'k' && event.ctrlKey !== event.metaKey && !editingOnMac
      const slashKey = slash && event.key === '/' && !event.ctrlKey && !event.metaKey && !isTypingTarget(event.target)
      if (!commandK && !slashKey) return
      if (!session && overlayIsOpen()) return
      event.preventDefault()
      if (session) {
        input.current?.focus()
        input.current?.select()
        if (session.mode !== 'all') open('all', input.current?.value)
      } else open()
    }
    document.addEventListener('keydown', shortcut)
    return () => document.removeEventListener('keydown', shortcut)
  }, [mac, open, session, slash])

  return (
    <Dialog.Root open={!!session} onOpenChange={(next) => next ? open() : close()}>
      <Dialog.Trigger
        aria-keyshortcuts="Meta+K Control+K"
        aria-label="Search repository"
        className={SEARCH_TRIGGER}
      >
        <SearchTriggerLabel mac={mac} />
      </Dialog.Trigger>
      {session && (
        <Dialog.Portal>
          <Dialog.Overlay className="fixed inset-0 z-50 bg-black/60" />
          <Dialog.Content
            aria-describedby={undefined}
            className="fixed top-2 left-1/2 z-50 flex max-h-[calc(100dvh-1rem)] w-[calc(100%-1rem)] max-w-[700px] -translate-x-1/2 flex-col overflow-hidden rounded-xl border border-border bg-popover text-popover-foreground shadow-[var(--shadow-pop)] outline-none sm:top-[min(13dvh,120px)] sm:max-h-[min(640px,85dvh)] sm:w-[calc(100%-2rem)]"
            onOpenAutoFocus={(event) => {
              event.preventDefault()
              previousFocus.current = document.activeElement instanceof HTMLElement ? document.activeElement : null
              input.current?.focus()
              input.current?.select()
            }}
            onCloseAutoFocus={(event) => {
              if (document.activeElement !== document.body) {
                event.preventDefault()
              } else if (previousFocus.current?.isConnected) {
                event.preventDefault()
                previousFocus.current.focus({ preventScroll: true })
              }
            }}
          >
            <Dialog.Title className="sr-only">{PLACEHOLDERS[session.mode]}</Dialog.Title>
            <SearchPalette
              filter={session.mode}
              initialQuery={session.query}
              input={input}
              params={params}
              repo={repo}
            />
          </Dialog.Content>
        </Dialog.Portal>
      )}
    </Dialog.Root>
  )
}

function SearchPalette({ filter, initialQuery, input, params, repo }: SearchProps & {
  filter: keyof typeof PLACEHOLDERS
  initialQuery: string
  input: React.RefObject<HTMLInputElement | null>
}) {
  const { close } = useRepositorySearch()
  const { view } = useViewingAs()
  const routeSearch = useSearch({ strict: false })
  const version = useMemo(() => repositoryVersion(parseRepositoryVersionSearch(routeSearch)), [routeSearch])
  const [query, setQuery] = useState(initialQuery)
  const [settledQuery, setSettledQuery] = useState(initialQuery.trim())
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [limit, setLimit] = useState(PAGE_SIZE)
  const [paging, setPaging] = useState<{ error?: string; loading?: boolean }>({})
  const listRef = useRef<HTMLDivElement>(null)
  const listId = useId()
  const openWhenReady = useRef(false)
  const keyboardSelection = useRef(false)
  const scope = useRepoScope(repo)
  const search = query.trim()

  useEffect(() => {
    const timer = setTimeout(() => setSettledQuery(search), 180)
    return () => clearTimeout(timer)
  }, [search])

  const found = useRepositorySearchResults({ filter, params, query: settledQuery, repo, scope: settledQuery.length <= QUEUE_SEARCH_LIMIT ? scope : null, view })
  const { owner, repo: repoName } = params
  const loadFiles = useCallback(
    (signal: AbortSignal) => loadRepoContent({
      data: { owner, repo: repoName, view, ...repositoryVersionSearch(version) },
      signal,
    }),
    [owner, repoName, version, view],
  )
  const showFiles = filter === 'all' && repo.lifecycle_state === 'Ready'
  const files = useCachedResource({
    fallbackError: 'Repository files are unavailable.',
    identity: showFiles ? repoCodeCacheKeys(repo, scope, view, null, version).contentIdentity : null,
    load: loadFiles,
    resource: repoContentResource,
    version: repoCodeRefreshVersion(repo, version),
  })
  const pending = search !== settledQuery
  const { rows, total } = useMemo(() => repositorySearchRows({
    files: files.value?.files ?? [],
    filter,
    limit,
    query: search,
    results: pending ? EMPTY_RESULTS : found.results,
  }), [files.value, filter, found.results, limit, pending, search])
  const active = Math.max(0, rows.findIndex((row) => row.id === selectedId))
  const activeRow = rows[active]
  const failure = (pending ? null : found.failure) ?? (files.error ? files : null)
  const loading = pending || !found.loaded || (showFiles && files.status === 'loading')
  const hasMorePages = !pending && found.hasMore && (filter !== 'all' || search !== '')
  const more = rows.length < total || hasMorePages

  function openActive() {
    listRef.current?.querySelector<HTMLElement>('[aria-selected="true"]')?.click()
  }

  useEffect(() => {
    if (keyboardSelection.current) {
      listRef.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' })
    }
    if (openWhenReady.current && (!loading || failure)) {
      openWhenReady.current = false
      if (!failure && document.activeElement === input.current) openActive()
    }
  }, [active, activeRow?.id, failure, input, loading])

  function onKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (event.nativeEvent.isComposing) return
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault()
      if (!rows.length) return
      keyboardSelection.current = true
      openWhenReady.current = false
      const next = (active + (event.key === 'ArrowDown' ? 1 : -1) + rows.length) % rows.length
      setSelectedId(rows[next]?.id ?? null)
    } else if (event.key === 'Enter') {
      event.preventDefault()
      const exactFile = activeRow?.kind === 'file' && activeRow.path.split('/').pop()?.toLowerCase() === search.toLowerCase()
      if (loading && !failure && !selectedId && !exactFile) openWhenReady.current = true
      else openActive()
    }
  }

  async function loadMore() {
    setPaging({ loading: true })
    try {
      if (hasMorePages && (filter === 'all' || rows.length === total)) await found.loadMore()
      if (input.current?.value !== query) return
      setLimit((value) => value + PAGE_SIZE)
      setPaging({})
      input.current.focus()
    } catch (error) {
      if (input.current?.value !== query) return
      setPaging({ error: resourceErrorMessage(error, 'More results are unavailable.') })
    }
  }

  return (
    <>
      <div className="flex h-[52px] shrink-0 items-center gap-3 px-3.5 sm:h-[60px] sm:px-[18px]">
        <Search aria-hidden className="size-[18px] text-muted-foreground" />
        <input
          aria-activedescendant={activeRow ? `${listId}-${active}` : undefined}
          aria-autocomplete="list"
          aria-controls={listId}
          aria-expanded
          aria-label={filter === 'all' ? 'Search requests, history and files' : PLACEHOLDERS[filter]}
          autoCapitalize="off"
          autoComplete="off"
          className="h-full min-w-0 flex-1 bg-transparent text-base tracking-[-.01em] outline-none placeholder:text-muted-foreground sm:text-[17px]"
          onChange={(event) => {
            openWhenReady.current = false
            keyboardSelection.current = false
            setQuery(event.target.value)
            setSelectedId(null)
            setLimit(PAGE_SIZE)
            setPaging({})
            if (listRef.current) listRef.current.scrollTop = 0
          }}
          onKeyDown={onKeyDown}
          placeholder={PLACEHOLDERS[filter]}
          ref={input}
          role="combobox"
          spellCheck={false}
          value={query}
        />
        <Dialog.Close aria-label="Close search" className="rounded px-1.5 py-0.5 text-xs text-muted-foreground hover:text-foreground focus-visible:outline-2 sm:bg-muted">
          <kbd className="max-sm:hidden">esc</kbd>
          <X className="size-5 sm:hidden" />
        </Dialog.Close>
      </div>
      <div className="min-h-0 overflow-y-auto overscroll-contain border-t border-border p-1.5" ref={listRef}>
        <div aria-label="Search results" id={listId} role="listbox">
          {rows.map((row, index) => (
            <SearchRow
              active={index === active}
              best={index === 0 && !!search}
              switchVersion={filter === 'versions'}
              file={typeof routeSearch.file === 'string' ? routeSearch.file : undefined}
              id={`${listId}-${index}`}
              key={row.id}
              onNavigate={close}
              onPoint={() => {
                keyboardSelection.current = false
                openWhenReady.current = false
                setSelectedId(row.id)
              }}
              params={params}
              query={search}
              row={row}
              version={repositoryVersionSearch(version)}
            />
          ))}
        </div>
        {failure ? (
          <div className="flex items-center justify-between gap-3 p-3 text-xs text-danger-strong" role="alert">
            <span>{failure.error}</span>
            <Button onClick={failure.retry} size="sm" type="button" variant="secondary">Retry</Button>
          </div>
        ) : !rows.length && (
          <output className="block py-8 text-center text-[13px] text-muted-foreground">{loading ? 'Searching…' : 'No matches.'}</output>
        )}
        {more && (
          <div className="flex items-center gap-3 p-2 text-xs">
            <Button disabled={paging.loading} onClick={() => void loadMore()} size="sm" type="button" variant="secondary">Load more</Button>
            {paging.error && <span className="text-danger-strong" role="alert">{paging.error}</span>}
          </div>
        )}
      </div>
      <div className="flex shrink-0 items-center gap-4 border-t border-border px-[18px] py-2 text-xs text-muted-foreground [&_kbd]:rounded [&_kbd]:bg-muted [&_kbd]:px-1.5 [&_kbd]:py-0.5">
        <span className="max-sm:hidden"><kbd>↑</kbd> <kbd>↓</kbd> move</span>
        <span className="max-sm:hidden"><kbd>↵</kbd> open</span>
        <span aria-live="polite" className="tabular-nums sm:ml-auto">
          {loading && !failure && rows.length ? 'Searching…' : `${total}${hasMorePages ? '+' : ''} ${total === 1 && !hasMorePages ? 'result' : 'results'}`}
        </span>
      </div>
    </>
  )
}
