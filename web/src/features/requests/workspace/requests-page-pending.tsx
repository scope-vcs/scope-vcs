import { useAuth } from '@clerk/tanstack-react-start'
import { useParams } from '@tanstack/react-router'
import { useState, type ReactNode } from 'react'
import { PendingSurface } from '@/components/pending-surface'
import {
  readRequestWorkspaceCollapsed,
  saveRequestWorkspaceCollapsed,
} from './request-workspace-collapse'
import { RequestTabStripPlaceholder } from './request-tab-strip'
import { RequestWorkspaceShell } from './request-workspace-shell'
import { RequestWorkspaceSidebar } from './request-workspace-sidebar'

const ignore = () => {}
const noOpenTabs: ReadonlySet<string> = new Set()

export function RequestsPagePending({ children }: { children?: ReactNode }) {
  const { isSignedIn } = useAuth()
  const params = useParams({ from: '/$owner/$repo' })
  const selectedId = useParams({ strict: false, select: (value) => value.requestId })
  const [collapsed, setCollapsed] = useState(readRequestWorkspaceCollapsed)
  const changeCollapsed = (value: boolean) => {
    setCollapsed(value)
    saveRequestWorkspaceCollapsed(value)
  }
  return (
    <PendingSurface label="Loading requests">
      <RequestWorkspaceShell
        collapsed={collapsed}
        detailOpenOnMobile={Boolean(children)}
        onCollapsedChange={changeCollapsed}
        sidebar={
          <RequestWorkspaceSidebar
            actionError={null}
            collapsed={collapsed}
            error={null}
            focus={false}
            loading={false}
            maintainer={isSignedIn === false ? false : null}
            onAction={ignore}
            onCollapsedChange={changeCollapsed}
            onCustomSnooze={ignore}
            onFocusToggle={ignore}
            onLoadMore={ignore}
            onPin={ignore}
            onRetry={ignore}
            openTabIds={noOpenTabs}
            pages={undefined}
            params={params}
            pendingId={null}
            selectedId={selectedId}
            skeleton
          />
        }
        tabStrip={selectedId ? <RequestTabStripPlaceholder /> : null}
      >
        {children}
      </RequestWorkspaceShell>
    </PendingSurface>
  )
}
