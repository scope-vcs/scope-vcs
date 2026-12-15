import { useCallback, useMemo, useState } from 'react'
import {
  closeWorkspaceTab,
  emptyWorkspaceTabState,
  openWorkspaceTab,
  pruneWorkspaceTabs,
} from './workspace-tab-model'

export function useWorkspaceTabs({
  activeId,
}: {
  activeId: string | null
}) {
  const [state, setState] = useState(() =>
    activeId ? openWorkspaceTab(emptyWorkspaceTabState, activeId, false) : emptyWorkspaceTabState,
  )

  const [openedActiveId, setOpenedActiveId] = useState(activeId)
  if (activeId !== openedActiveId) {
    setOpenedActiveId(activeId)
    if (activeId) setState((current) => openWorkspaceTab(current, activeId, false))
  }

  const open = useCallback((id: string, pinned: boolean) => {
    setOpenedActiveId(id)
    setState((current) => openWorkspaceTab(current, id, pinned))
  }, [])

  const close = useCallback((id: string, availableIds: ReadonlySet<string>) => {
    const result = closeWorkspaceTab(
      pruneWorkspaceTabs(state, availableIds),
      activeId,
      id,
    )
    setState(result.state)
    return result
  }, [activeId, state])

  return useMemo(() => ({ close, open, state }), [close, open, state])
}
