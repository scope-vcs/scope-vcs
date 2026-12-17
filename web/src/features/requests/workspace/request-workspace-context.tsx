import type { RequestQueuePages } from './request-list-model'
import type { RequestAttentionCommand } from './request-attention-api'
import { createContext, use, useEffect, type ReactNode } from 'react'
import type { RequestQueueItemResponse } from '@/api/types.generated'

type RequestWorkspaceContextValue = {
  childrenError?: string | null
  act: (command: RequestAttentionCommand) => void
  pending: boolean
  sidebarVisible: boolean
  toggleSidebar: () => void
  demandQueue: () => () => void
}

type RequestWorkspaceQueueValue = {
  pages?: RequestQueuePages
  selected: RequestQueueItemResponse | null
}

const RequestWorkspaceContext = createContext<RequestWorkspaceContextValue | null>(null)
const RequestWorkspaceQueueContext = createContext<RequestWorkspaceQueueValue | null>(null)

export function RequestWorkspaceProvider({ children, queue, value }: {
  children: ReactNode
  queue: RequestWorkspaceQueueValue
  value: RequestWorkspaceContextValue
}) {
  return (
    <RequestWorkspaceContext value={value}>
      <RequestWorkspaceQueueContext value={queue}>{children}</RequestWorkspaceQueueContext>
    </RequestWorkspaceContext>
  )
}

export function useRequestWorkspace() {
  return use(RequestWorkspaceContext)
}

export function useRequestWorkspaceQueue() {
  const demand = use(RequestWorkspaceContext)?.demandQueue
  useEffect(() => demand?.(), [demand])
  return use(RequestWorkspaceQueueContext)
}
