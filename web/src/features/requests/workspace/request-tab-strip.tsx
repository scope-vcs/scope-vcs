import type { RepoParams } from '@/api/types'
import { TabOverflowMenu, useStripOverflow } from '@/components/workspace-tab-strip'
import { isTypingTarget } from '@/lib/keyboard-target'
import { useParams, useRouter } from '@tanstack/react-router'
import { X } from 'lucide-react'
import { useCallback, useEffect, useMemo, useRef } from 'react'
import { RequestStateMark } from '../detail/request-state-mark'
import {
  requestTabForShortcut,
  requestTabLabel,
  requestTabShowsChanges,
  type RequestTab,
} from './request-tab-model'
import { useRequestTabStore, useRequestTabs } from './request-tab-store'
import './request-tab-strip.css'

export function RequestTabStripPlaceholder() {
  return <div aria-hidden="true" className="request-tab-strip" />
}

export function RequestTabStrip({ params, scope }: { params: RepoParams; scope: string | null }) {
  const router = useRouter()
  const selectedId = useParams({ strict: false, select: (value) => value.requestId })
  const store = useRequestTabStore(scope)
  const { activeId, tabs, unavailableIds } = useRequestTabs(scope)
  const tabListRef = useRef<HTMLDivElement>(null)
  const tabRefs = useMemo(() => new Map<string, HTMLButtonElement>(), [])
  const hiddenTabs = useStripOverflow({ activeId, tabListRef, tabRefs, tabs })
  const tabStopId = tabs.some((tab) => tab.id === activeId) ? activeId : tabs[0]?.id

  const open = useCallback((tab: RequestTab) => {
    void router.navigate({
      to: tab.location.pathname,
      search: tab.location.search,
      hash: tab.location.hash,
    })
  }, [router])

  function activate(id: string) {
    const tab = tabs.find((candidate) => candidate.id === id)
    if (tab) open(tab)
  }

  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if (!event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return
      if (isTypingTarget(event.target)) return
      const tab = requestTabForShortcut(tabs, event.code)
      if (!tab) return
      event.preventDefault()
      open(tab)
    }
    document.addEventListener('keydown', onKeyDown)
    return () => document.removeEventListener('keydown', onKeyDown)
  }, [open, tabs])

  if (tabs.length === 0) {
    return selectedId && !unavailableIds.has(selectedId) ? <RequestTabStripPlaceholder /> : null
  }
  if (!store) return null
  const activeTab = tabs.find((tab) => tab.id === activeId) ?? null

  function close(id: string) {
    if (!store) return
    const closed = store.close(id)
    if (closed.closedActive) {
      if (closed.next) open(closed.next)
      else void router.navigate({ params, to: '/$owner/$repo/requests' })
    }
    requestAnimationFrame(() => {
      if (closed.focusId) tabRefs.get(closed.focusId)?.focus()
    })
  }

  function moveFocus(event: React.KeyboardEvent, id: string) {
    const index = tabs.findIndex((tab) => tab.id === id)
    const targets: Record<string, number> = {
      ArrowLeft: (index - 1 + tabs.length) % tabs.length,
      ArrowRight: (index + 1) % tabs.length,
      Home: 0,
      End: tabs.length - 1,
    }
    if (event.key === 'Delete') {
      event.preventDefault()
      close(id)
      return
    }
    const target = targets[event.key]
    if (target === undefined) return
    event.preventDefault()
    const next = tabs[target]
    if (next) tabRefs.get(next.id)?.focus()
  }

  return (
    <div className="request-tab-strip">
      <div aria-label="Open requests" className="request-tab-list" ref={tabListRef} role="tablist">
        {tabs.map((tab, index) => {
          const active = tab.id === activeId
          const label = requestTabLabel(tab)
          const changes = requestTabShowsChanges(tab)
          return (
            <div
              className="request-tab"
              data-active={active || undefined}
              data-arrived={tab.arrivedFromExternal || undefined}
              data-preview={!tab.pinned || undefined}
              key={tab.id}
              onAuxClick={(event) => {
                if (event.button !== 1) return
                event.preventDefault()
                close(tab.id)
              }}
              onMouseDown={(event) => {
                if (event.button === 1) event.preventDefault()
              }}
              role="presentation"
            >
              <button
                aria-keyshortcuts={index < 9 ? `Alt+${index + 1} Delete` : 'Delete'}
                aria-label={[
                  label,
                  changes ? 'Changes' : null,
                  tab.pinned ? null : 'preview',
                  tab.arrivedFromExternal ? 'opened in another window' : null,
                ].filter(Boolean).join(', ')}
                aria-selected={active}
                className="request-tab-button"
                onClick={(event) => {
                  if (event.detail <= 1) open(tab)
                }}
                onDoubleClick={() => store.pin(tab.id)}
                onKeyDown={(event) => moveFocus(event, tab.id)}
                ref={(node) => {
                  if (!node) return
                  tabRefs.set(tab.id, node)
                  return () => {
                    tabRefs.delete(tab.id)
                  }
                }}
                role="tab"
                tabIndex={tab.id === tabStopId ? 0 : -1}
                title={tab.title ? `${tab.handle} · ${tab.title}` : tab.handle}
                type="button"
              >
                <RequestStateMark className="size-3.5" mark={tab.stateMark} />
                <span className="request-tab-label">{label}</span>
                {changes && <span className="request-tab-view">Changes</span>}
                {tab.arrivedFromExternal && <span aria-hidden="true" className="request-tab-arrival" />}
              </button>
              <button
                aria-label={`Close ${label}`}
                className="request-tab-close"
                onClick={() => close(tab.id)}
                tabIndex={-1}
                title={`Close ${label}`}
                type="button"
              >
                <X aria-hidden="true" />
              </button>
            </div>
          )
        })}
      </div>
      {activeTab && (
        <button
          className="sr-only shrink-0 self-center rounded px-2 py-1 text-xs text-muted-foreground focus-visible:not-sr-only focus-visible:outline focus-visible:outline-2 focus-visible:outline-ring"
          onClick={() => close(activeTab.id)}
          type="button"
        >
          Close {requestTabLabel(activeTab)}
        </button>
      )}
      {hiddenTabs.length > 0 && (
        <TabOverflowMenu
          ariaLabel={`${hiddenTabs.length} more open ${hiddenTabs.length === 1 ? 'request' : 'requests'}`}
          className="request-tab-overflow"
          itemClassName="gap-2"
          itemTitle={(tab) => tab.title ? `${tab.handle} · ${tab.title}` : tab.handle}
          onActivate={activate}
          renderItem={(tab) => (
            <>
              <RequestStateMark className="size-3.5" mark={tab.stateMark} />
              <span className="truncate">{requestTabLabel(tab)}</span>
            </>
          )}
          tabs={hiddenTabs}
        />
      )}
    </div>
  )
}
