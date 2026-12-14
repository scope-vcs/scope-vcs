import { cn } from '@/lib/utils'
import {
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from 'react'

type PopoverTriggerProps = {
  'aria-controls': string
  'aria-expanded': boolean
  'aria-haspopup': 'dialog'
  onClick: () => void
  ref: RefObject<HTMLButtonElement | null>
}

const ALIGN_CLASS = {
  center: 'left-1/2 right-auto -translate-x-1/2',
  end: 'left-auto right-0',
  start: 'left-0 right-auto',
} as const

export function Popover({
  align = 'end',
  className,
  label,
  renderPanel,
  renderTrigger,
}: {
  align?: keyof typeof ALIGN_CLASS | 'auto'
  className?: string
  label: string
  renderPanel: (close: () => void) => ReactNode
  renderTrigger: (props: PopoverTriggerProps) => ReactNode
}) {
  const [open, setOpen] = useState(false)
  const panelRef = useRef<HTMLDialogElement>(null)
  const rootRef = useRef<HTMLDivElement>(null)
  const triggerRef = useRef<HTMLButtonElement>(null)
  const panelId = useId()

  useEffect(() => {
    if (!open) return
    function closeOnOutsidePointer(event: PointerEvent) {
      if (rootRef.current && !rootRef.current.contains(event.target as Node)) {
        setOpen(false)
      }
    }
    function closeOnEscape(event: KeyboardEvent) {
      if (event.key !== 'Escape') return
      event.preventDefault()
      setOpen(false)
      triggerRef.current?.focus()
    }
    document.addEventListener('pointerdown', closeOnOutsidePointer)
    document.addEventListener('keydown', closeOnEscape)
    return () => {
      document.removeEventListener('pointerdown', closeOnOutsidePointer)
      document.removeEventListener('keydown', closeOnEscape)
    }
  }, [open])

  useLayoutEffect(() => {
    const panel = panelRef.current
    const root = rootRef.current
    if (!open || align !== 'auto' || !panel || !root) return
    const updateOffset = () => {
      const anchor = root.getBoundingClientRect()
      const main = root.closest('main')
      const below = window.innerHeight - anchor.bottom - VIEWPORT_GUTTER
      const above = anchor.top - (main?.getBoundingClientRect().top ?? 0) - VIEWPORT_GUTTER
      const flip = below < panel.scrollHeight && above > below
      panel.style.top = flip ? 'auto' : '100%'
      panel.style.bottom = flip ? 'calc(100% + 4px)' : 'auto'
      panel.style.maxHeight = `${Math.max(0, flip ? above : below)}px`
      panel.style.overflowY = 'auto'
      const left = autoPopoverOffset({
        anchorLeft: anchor.left,
        anchorWidth: anchor.width,
        panelWidth: panel.offsetWidth,
        viewportWidth: main?.clientWidth ?? document.documentElement.clientWidth,
      })
      panel.style.left = `${left}px`
    }
    updateOffset()
    const observer = new ResizeObserver(updateOffset)
    observer.observe(root)
    observer.observe(panel)
    window.addEventListener('resize', updateOffset)
    return () => {
      observer.disconnect()
      window.removeEventListener('resize', updateOffset)
    }
  }, [align, open])

  function close() {
    setOpen(false)
  }

  return (
    <div
      className="relative"
      onBlur={(event) => {
        const next = event.relatedTarget
        if (open && next instanceof Node && !rootRef.current?.contains(next)) close()
      }}
      ref={rootRef}
    >
      {renderTrigger({
        'aria-controls': panelId,
        'aria-expanded': open,
        'aria-haspopup': 'dialog',
        onClick: () => setOpen((value) => !value),
        ref: triggerRef,
      })}
      {open && (
        <dialog
          aria-label={label}
          className={cn(
            'absolute top-full z-50 m-0 mt-1 max-w-none rounded-lg border border-border bg-popover p-3 text-popover-foreground shadow-[var(--shadow-pop)]',
            align === 'auto' ? 'right-auto' : ALIGN_CLASS[align],
            className,
          )}
          id={panelId}
          open
          ref={panelRef}
        >
          {renderPanel(close)}
        </dialog>
      )}
    </div>
  )
}

const VIEWPORT_GUTTER = 16

function autoPopoverOffset({
  anchorLeft,
  anchorWidth,
  panelWidth,
  viewportWidth,
}: {
  anchorLeft: number
  anchorWidth: number
  panelWidth: number
  viewportWidth: number
}) {
  const lastPanelLeft = viewportWidth - VIEWPORT_GUTTER - panelWidth
  if (anchorLeft <= lastPanelLeft) return Math.max(VIEWPORT_GUTTER, anchorLeft) - anchorLeft
  const endAligned = anchorLeft + anchorWidth - panelWidth
  if (endAligned >= VIEWPORT_GUTTER && endAligned <= lastPanelLeft) return endAligned - anchorLeft
  return Math.max(VIEWPORT_GUTTER, lastPanelLeft) - anchorLeft
}
