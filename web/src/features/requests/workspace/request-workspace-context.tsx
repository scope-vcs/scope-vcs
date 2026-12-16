import type { RequestQueuePages } from './request-list-model'
import type { RequestAttentionCommand } from './request-attention-api'
import { createContext, use, type ReactNode } from 'react'
import type { RequestQueueItemResponse } from '@/api/types.generated'

type RequestWorkspaceContextValue = {
  pages?: RequestQueuePages
  childrenError?: string | null
  selected: RequestQueueItemResponse | null
  act: (command: RequestAttentionCommand) => void
  pending: boolean
  sidebarVisible: boolean
  toggleSidebar: () => void
}

const RequestWorkspaceContext = createContext<RequestWorkspaceContextValue | null>(null)

export function RequestWorkspaceProvider({ children, value }: { children: ReactNode; value: RequestWorkspaceContextValue }) {
  return <RequestWorkspaceContext value={value}>{children}</RequestWorkspaceContext>
}

export function useRequestWorkspace() {
  return use(RequestWorkspaceContext)
}
