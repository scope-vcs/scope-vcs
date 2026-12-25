import { useAuth } from '@clerk/tanstack-react-start'
import { isNotFound, useMatch } from '@tanstack/react-router'
import { createContext, use, useLayoutEffect, useRef, type ReactNode, type RefObject } from 'react'
import { repoChangeGeneration } from '../features/repo-detail/repo-resource'
import { pageResourceFailed } from './cached-resource'
import { onServer, perPage } from './page-state'

export const ROUTE_DATA_BUDGET_MS = 3_000

const SERVER_RENDER_BUDGET_MS = 1_000
const serverRender = perPage(() => ({ deadline: Date.now() + SERVER_RENDER_BUDGET_MS }))

export function routeDataDeadline() {
  return onServer ? serverRender().deadline : Date.now() + ROUTE_DATA_BUDGET_MS
}

export const ROUTE_PAINT_MARK = 'scope:route-paint'

export type RouteDataLoaded = { generation: number; viewerId: string | null; settled: boolean }

const RouteDataContext = createContext<RefObject<boolean> | null>(null)

let checked = false

export function checkRouteData(enabled: boolean) {
  checked = enabled
}

export function RouteData({ children, loaded }: { children: ReactNode; loaded: RouteDataLoaded | null | undefined }) {
  const { isLoaded, userId } = useAuth()
  const routeId = useMatch({ strict: false, select: (match) => match.routeId })
  const enforced = Boolean(loaded && loaded.settled && isLoaded && (userId ?? null) === loaded.viewerId && loaded.generation === repoChangeGeneration())
  const painted = useRef(false)
  useLayoutEffect(() => {
    if (enforced && !painted.current) performance.mark(ROUTE_PAINT_MARK, { detail: { routeId } })
    painted.current = true
  }, [enforced, routeId])
  return <RouteDataContext value={enforced ? painted : null}>{children}</RouteDataContext>
}

export function useRouteFirstPaint() {
  const painted = use(RouteDataContext)
  return checked && painted !== null && !painted.current
}

export async function settlesBy(deadline: number, work: Promise<unknown>) {
  let timer: ReturnType<typeof setTimeout> | undefined
  const budget = new Promise<false>((resolve) => {
    timer = setTimeout(() => resolve(false), Math.max(0, deadline - Date.now()))
  })
  try {
    return await Promise.race([Promise.allSettled([work]).then(() => true), budget])
  } finally {
    clearTimeout(timer)
  }
}

export async function settleRouteData(
  { deadline, generation, viewerId }: Pick<RouteDataLoaded, 'generation' | 'viewerId'> & { deadline: number },
  loads: ReadonlyArray<Promise<unknown> | null>,
): Promise<RouteDataLoaded> {
  const settled = await settlesBy(deadline, Promise.allSettled(loads.filter((load) => load !== null)))
  return { generation, viewerId, settled: settled && !(onServer && pageResourceFailed()) }
}

export async function loadsForServerRender(load: () => Promise<unknown>) {
  const loading = load()
  if (!await settlesBy(routeDataDeadline(), loading)) return false
  try {
    await loading
    return true
  } catch (error) {
    if (isNotFound(error)) throw error
    return false
  }
}
