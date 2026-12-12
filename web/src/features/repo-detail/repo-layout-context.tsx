import { repoViews, type RepoViews } from '../../api/repo-views'
import type { RepoLiveState } from '@/api/types'
import type { RepoChangeEvent, RepoSummaryResponse } from '@/api/types.generated'
import { useAuth } from '@clerk/tanstack-react-start'
import { repoResourceScope } from './repo-resource-scope'
import {
  createContext,
  type ReactNode,
  use,
  useEffect,
  useMemo,
} from 'react'
import type { SubscribeToRepoChanges } from './repo-live-refresh'
import { forgetRepoSummary, repoSummaryResource } from './repo-summary-resource'

type RepoLayoutContextValue = {
  live: RepoLiveState
  subscribe: SubscribeToRepoChanges
  summaryIdentity: string
  views: RepoViews
}

const RepoLayoutContext = createContext<RepoLayoutContextValue | null>(null)

export function RepoLayoutProvider({
  children,
  live,
  subscribe,
  summaryIdentity,
}: {
  children: ReactNode
  live: RepoLiveState
  subscribe: SubscribeToRepoChanges
  summaryIdentity: string
}) {
  const views = useMemo(() => repoViews(live.repo), [live.repo])
  const value = useMemo(() => ({ live, subscribe, summaryIdentity, views }), [live, subscribe, summaryIdentity, views])
  return (
    <RepoLayoutContext.Provider value={value}>
      {children}
    </RepoLayoutContext.Provider>
  )
}

export function useRepoLayout() {
  return useRepoLayoutContext().live
}

export function useRepoScope(repo: RepoSummaryResponse) {
  const { isLoaded, userId } = useAuth()
  return isLoaded ? repoResourceScope(repo, userId ?? null) : null
}

export function useLoadedRepoLayout(): RepoLiveState | null {
  return use(RepoLayoutContext)?.live ?? null
}

export function useRepoSummaryRetention() {
  const { summaryIdentity } = useRepoLayoutContext()
  return useMemo(() => ({
    refresh: () => repoSummaryResource.invalidate(summaryIdentity),
    forget: () => forgetRepoSummary(summaryIdentity),
  }), [summaryIdentity])
}

export function useRepoViews() {
  return useRepoLayoutContext().views
}

export function useRepoChangeSubscription(
  listener: (event: RepoChangeEvent) => void,
) {
  const { subscribe } = useRepoLayoutContext()
  useEffect(() => subscribe(listener), [listener, subscribe])
}

function useRepoLayoutContext() {
  const context = use(RepoLayoutContext)
  if (!context) throw new Error('repository layout context is unavailable')
  return context
}
