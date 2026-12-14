import { useLayoutEffect, type RefObject } from 'react'

export function useRevealSelection(container: RefObject<HTMLElement | null>, visibleIds: string, selectedId?: string) {
  useLayoutEffect(() => {
    const panel = container.current
    const current = panel?.querySelector<HTMLElement>('[aria-current="page"]')
    if (!current || !panel) return
    const revealSelection = () => {
      if (panel.scrollHeight <= panel.clientHeight) return
      const row = current.getBoundingClientRect()
      const bounds = panel.getBoundingClientRect()
      if (row.top < bounds.top || row.bottom > bounds.bottom) {
        panel.scrollBy(0, row.top < bounds.top ? row.top - bounds.top : row.bottom - bounds.bottom)
      }
    }
    revealSelection()
    const observer = new ResizeObserver(revealSelection)
    observer.observe(panel)
    return () => observer.disconnect()
  }, [container, selectedId, visibleIds])
}
