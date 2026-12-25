import { useCallback, useRef, useSyncExternalStore } from 'react'

function subscribe() {
  return () => {}
}

export function useHydrated() {
  return useSyncExternalStore(
    subscribe,
    () => true,
    () => false,
  )
}

export function useTakeServerRendered() {
  const serverRendered = useRef(!useHydrated())
  return useCallback(() => {
    const first = serverRendered.current
    serverRendered.current = false
    return first
  }, [])
}
