import { useAuth } from '@clerk/tanstack-react-start'
import { useMatch } from '@tanstack/react-router'
import { createContext, use, useLayoutEffect, useRef, type ReactNode, type RefObject } from 'react'

export const ROUTE_DATA_BUDGET_MS = 3_000

export const ROUTE_PAINT_MARK = 'scope:route-paint'

export type RouteDataLoaded = { viewerId: string | null; settled: boolean; current: () => boolean }

const RouteDataContext = createContext<RefObject<boolean> | null>(null)

let checked = false

export function checkRouteData(enabled: boolean) {
  checked = enabled
}

export function RouteData({ children, loaded }: { children: ReactNode; loaded: RouteDataLoaded | null | undefined }) {
  const { isLoaded, userId } = useAuth()
  const routeId = useMatch({ strict: false, select: (match) => match.routeId })
  const enforced = Boolean(loaded && loaded.settled && isLoaded && (userId ?? null) === loaded.viewerId && loaded.current())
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

export async function settleRouteData(
  { current, deadline, viewerId }: Pick<RouteDataLoaded, 'current' | 'viewerId'> & { deadline: number },
  loads: ReadonlyArray<Promise<unknown> | null>,
): Promise<RouteDataLoaded> {
  let timer: ReturnType<typeof setTimeout> | undefined
  const budget = new Promise<false>((resolve) => {
    timer = setTimeout(() => resolve(false), Math.max(0, deadline - Date.now()))
  })
  try {
    const settled = await Promise.race([
      Promise.allSettled(loads.filter((load) => load !== null)).then(() => true),
      budget,
    ])
    return { current, viewerId, settled }
  } finally {
    clearTimeout(timer)
  }
}
