import { useLayoutEffect, type RefObject } from 'react'

export function revealWithin(panel: Element, current: Element) {
  if (panel.scrollHeight <= panel.clientHeight) return
  const row = current.getBoundingClientRect()
  const bounds = panel.getBoundingClientRect()
  if (row.top < bounds.top || row.bottom > bounds.bottom) {
    panel.scrollBy(0, row.top < bounds.top ? row.top - bounds.top : row.bottom - bounds.bottom)
  }
}

export function useRevealSelection(container: RefObject<HTMLElement | null>, layout: string, selectedId?: string) {
  useLayoutEffect(() => {
    if (!selectedId) return
    const panel = container.current
    const active = panel?.querySelector<HTMLElement>('[aria-current="page"]')
    const current = active?.closest<HTMLElement>('.request-workspace-row') ?? active
    if (!current || !panel) return
    const revealSelection = () => revealWithin(panel, current)
    revealSelection()
    const observer = new ResizeObserver(revealSelection)
    observer.observe(panel)
    observer.observe(current)
    return () => observer.disconnect()
  }, [container, selectedId, layout])
}
