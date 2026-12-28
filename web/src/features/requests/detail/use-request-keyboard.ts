import type { RequestQueueItemResponse, RequestQueueSection } from '@/api/types.generated'
import { isTypingTarget, overlayIsOpen } from '@/lib/keyboard-target'
import { useEffect } from 'react'
import type { RequestAttentionCommand } from '../workspace/request-attention-api'

const ROW_LINK = '.request-workspace-row-link'
const ROW = '.request-workspace-row'

export function useRequestKeyboard({
  focus,
  onAction,
  onCollapseToggle,
  onFocusToggle,
  rows,
  selectedId,
}: {
  focus: boolean
  onAction: (item: RequestQueueItemResponse, command: RequestAttentionCommand) => void
  onCollapseToggle: () => void
  onFocusToggle: () => void
  rows: Map<string, { item: RequestQueueItemResponse; section: RequestQueueSection }>
  selectedId?: string
}) {
  useEffect(() => {
    function handle(event: KeyboardEvent) {
      if (event.defaultPrevented || event.isComposing) return
      if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return
      if (isTypingTarget(event.target)) return
      if (overlayIsOpen()) return

      const links = [...document.querySelectorAll<HTMLElement>(ROW_LINK)].filter(
        (link) => link.offsetParent !== null,
      )
      const focusedRow = document.activeElement?.closest<HTMLElement>(ROW) ?? null
      const focusedIndex = links.findIndex((link) => focusedRow?.contains(link))

      if (event.key === 'j' || event.key === 'k') {
        const step = event.key === 'j' ? 1 : -1
        const next =
          focusedIndex === -1
            ? links.findIndex((link) => link.getAttribute('aria-current') === 'page') + (step === 1 ? 1 : -1)
            : focusedIndex + step
        const target = links[Math.min(links.length - 1, Math.max(0, next))]
        if (!target) return
        event.preventDefault()
        target.focus({ preventScroll: true })
        target.scrollIntoView({ block: 'nearest' })
        return
      }

      if (event.key === '[') {
        event.preventDefault()
        onCollapseToggle()
        return
      }

      if (event.key === 'f' || (event.key === 'Escape' && focus)) {
        event.preventDefault()
        onFocusToggle()
        return
      }

      const targetId = focusedRow?.dataset.requestId ?? selectedId
      const row = targetId ? rows.get(targetId) : undefined
      if (!row || row.item.open_approaches > 1) return
      const { item, section } = row

      if (event.key === 'e' && section === 'active' && item.attention.can_set_aside) {
        event.preventDefault()
        onAction(item, { action: 'settle' })
      } else if (event.key === 's' && section === 'active' && item.attention.can_set_aside) {
        const trigger = document.querySelector<HTMLElement>(
          `${ROW}[data-request-id="${CSS.escape(item.request.id)}"] [aria-label^="Snooze request"]`,
        )
        if (!trigger?.closest(ROW)?.getClientRects().length) return
        event.preventDefault()
        trigger.click()
      } else if (event.key === 'c' && section === 'unclaimed' && item.attention.can_claim) {
        event.preventDefault()
        onAction(item, { action: 'claim' })
      }
    }
    document.addEventListener('keydown', handle)
    return () => document.removeEventListener('keydown', handle)
  }, [focus, onAction, onCollapseToggle, onFocusToggle, rows, selectedId])
}
