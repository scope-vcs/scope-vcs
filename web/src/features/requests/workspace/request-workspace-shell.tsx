import { type CSSProperties, type ReactNode, useId, useState } from 'react'
import { PaneResizeHandle } from '@/components/pane-resize-handle'
import { WorkbenchPane } from '@/components/page-header'
import {
  FILE_PANE_MAX_WIDTH,
  clampFilePaneWidth,
  filePaneKeyboardWidth,
  FILE_PANE_MIN_WIDTH,
} from '@/components/file-workbench-width'
import './request-workspace-sidebar.css'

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
  const [width, setWidth] = useState(FILE_PANE_MAX_WIDTH)
  const sidebarId = useId()

  return (
    <WorkbenchPane>
      <div
        className="request-workspace-shell"
        data-collapsed={collapsed || undefined}
        data-detail-open={detailOpenOnMobile || undefined}
        data-focus={focus || undefined}
        style={{ '--request-workspace-sidebar-width': `${width}px` } as CSSProperties}
      >
        <div className="request-workspace-sidebar-container" id={sidebarId}>
          {sidebar}
        </div>
        <PaneResizeHandle
          className="request-workspace-resize-handle"
          controls={sidebarId}
          label="Requests sidebar width"
          max={FILE_PANE_MAX_WIDTH}
          min={0}
          onDrag={(distance) => {
            const next = requestWorkspaceWidthFromDrag(
              { startedCollapsed: collapsed, width },
              distance,
            )
            if (!next) return
            setWidth(next.width)
            onCollapsedChange(next.collapsed)
          }}
          onKey={(key) => {
            const next = requestWorkspaceWidthFromKey({ collapsed, width }, key)
            if (!next) return false
            setWidth(next.width)
            onCollapsedChange(next.collapsed)
            return true
          }}
          valueText={collapsed ? 'Collapsed' : `${width} pixels`}
          width={collapsed ? 0 : width}
        />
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
      width: clampFilePaneWidth(FILE_PANE_MIN_WIDTH + movement - REOPEN_DRAG_DISTANCE),
    }
  }

  const nextWidth = start.width + movement
  if (nextWidth < COLLAPSE_DRAG_THRESHOLD) {
    return { collapsed: true, width: start.width }
  }
  if (nextWidth < FILE_PANE_MIN_WIDTH) return null
  return { collapsed: false, width: clampFilePaneWidth(nextWidth) }
}

function requestWorkspaceWidthFromKey(
  state: RequestWorkspaceWidthState,
  key: string,
): RequestWorkspaceWidthState | null {
  if (state.collapsed) {
    if (key === 'ArrowRight') return { collapsed: false, width: FILE_PANE_MIN_WIDTH }
    if (key === 'End') return { collapsed: false, width: FILE_PANE_MAX_WIDTH }
    return null
  }
  if (key === 'ArrowLeft' && state.width === FILE_PANE_MIN_WIDTH) {
    return { collapsed: true, width: state.width }
  }
  const width = filePaneKeyboardWidth(state.width, key)
  return width === null ? null : { collapsed: false, width }
}
