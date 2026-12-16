import { type CSSProperties, type ReactNode, useId, useRef, useState } from 'react'
import { PaneResizeHandle } from '@/components/pane-resize-handle'
import { WorkbenchPane } from '@/components/page-header'
import './request-workspace-sidebar.css'

const SIDEBAR_MIN_WIDTH = 240
const SIDEBAR_MAX_WIDTH = 400
const SIDEBAR_DEFAULT_WIDTH = 312
const SIDEBAR_KEY_STEP = 16

type RequestWorkspaceShellProps = {
  children: ReactNode
  collapsed: boolean
  detailOpenOnMobile: boolean
  focus?: boolean
  onCollapsedChange: (collapsed: boolean) => void
  sidebar: ReactNode
}

export function RequestWorkspaceShell({
  children,
  collapsed,
  detailOpenOnMobile,
  focus = false,
  onCollapsedChange,
  sidebar,
}: RequestWorkspaceShellProps) {
  const [chosenWidth, setWidth] = useState<number | null>(null)
  const container = useRef<HTMLDivElement>(null)
  const measured = useRef<number | null>(null)
  const sidebarId = useId()
  const width = chosenWidth ?? SIDEBAR_DEFAULT_WIDTH

  function currentWidth() {
    if (chosenWidth !== null) return chosenWidth
    if (!collapsed && container.current) measured.current ??= clampSidebarWidth(container.current.offsetWidth)
    return measured.current ?? SIDEBAR_DEFAULT_WIDTH
  }

  return (
    <WorkbenchPane>
      <div
        className="request-workspace-shell"
        data-collapsed={collapsed || undefined}
        data-standalone={!sidebar || undefined}
        data-detail-open={detailOpenOnMobile || undefined}
        data-focus={focus || undefined}
        style={chosenWidth === null ? undefined : ({ '--request-workspace-sidebar-width': `${chosenWidth}px` } as CSSProperties)}
      >
        {sidebar && <div className="request-workspace-sidebar-container" id={sidebarId} ref={container}>
          {sidebar}
        </div>}
        {sidebar && <PaneResizeHandle
          className="request-workspace-resize-handle"
          controls={sidebarId}
          label="Requests sidebar width"
          max={SIDEBAR_MAX_WIDTH}
          min={0}
          onDrag={(distance) => {
            const next = requestWorkspaceWidthFromDrag(
              { startedCollapsed: collapsed, width: currentWidth() },
              distance,
            )
            if (!next) return
            setWidth(next.width)
            onCollapsedChange(next.collapsed)
          }}
          onKey={(key) => {
            const next = requestWorkspaceWidthFromKey({ collapsed, width: currentWidth() }, key)
            if (!next) return false
            setWidth(next.width)
            onCollapsedChange(next.collapsed)
            return true
          }}
          valueText={collapsed ? 'Collapsed' : `${width} pixels`}
          width={collapsed ? 0 : width}
        />}
        <section className="request-workspace-detail">{children}</section>
        {focus ? (
          <p className="request-workspace-focus-hint text-xs">focus · f or esc to leave</p>
        ) : null}
      </div>
    </WorkbenchPane>
  )
}

const COLLAPSE_DRAG_THRESHOLD = 150
const REOPEN_DRAG_DISTANCE = 32

type RequestWorkspaceWidthState = {
  collapsed: boolean
  width: number
}

type RequestWorkspaceWidthDrag = {
  startedCollapsed: boolean
  width: number
}

function requestWorkspaceWidthFromDrag(
  start: RequestWorkspaceWidthDrag,
  movement: number,
): RequestWorkspaceWidthState | null {
  if (start.startedCollapsed) {
    if (movement < REOPEN_DRAG_DISTANCE) return null
    return {
      collapsed: false,
      width: clampSidebarWidth(SIDEBAR_MIN_WIDTH + movement - REOPEN_DRAG_DISTANCE),
    }
  }

  const nextWidth = start.width + movement
  if (nextWidth < COLLAPSE_DRAG_THRESHOLD) {
    return { collapsed: true, width: start.width }
  }
  if (nextWidth < SIDEBAR_MIN_WIDTH) return null
  return { collapsed: false, width: clampSidebarWidth(nextWidth) }
}

function requestWorkspaceWidthFromKey(
  state: RequestWorkspaceWidthState,
  key: string,
): RequestWorkspaceWidthState | null {
  if (state.collapsed) {
    if (key === 'ArrowRight') return { collapsed: false, width: SIDEBAR_MIN_WIDTH }
    if (key === 'End') return { collapsed: false, width: SIDEBAR_MAX_WIDTH }
    return null
  }
  if (key === 'ArrowLeft' && state.width === SIDEBAR_MIN_WIDTH) {
    return { collapsed: true, width: state.width }
  }
  const width = sidebarKeyboardWidth(state.width, key)
  return width === null ? null : { collapsed: false, width }
}

function clampSidebarWidth(width: number) {
  return Math.min(SIDEBAR_MAX_WIDTH, Math.max(SIDEBAR_MIN_WIDTH, Math.round(width)))
}

function sidebarKeyboardWidth(width: number, key: string) {
  if (key === 'ArrowLeft') return clampSidebarWidth(width - SIDEBAR_KEY_STEP)
  if (key === 'ArrowRight') return clampSidebarWidth(width + SIDEBAR_KEY_STEP)
  if (key === 'Home') return SIDEBAR_MIN_WIDTH
  if (key === 'End') return SIDEBAR_MAX_WIDTH
  return null
}
