import { Button } from '@/components/ui/button'
import { LoaderCircle } from 'lucide-react'
import { useId, useLayoutEffect, useRef, type SubmitEvent, type ReactNode, type RefObject } from 'react'

export function RequestConfirmDialog({
  children,
  confirmDisabled = false,
  confirmLabel,
  destructive = false,
  onConfirm,
  onOpenChange,
  open,
  pending,
  returnFocus,
  title,
}: {
  children: ReactNode
  confirmDisabled?: boolean
  confirmLabel: string
  destructive?: boolean
  onConfirm: () => Promise<boolean>
  onOpenChange: (open: boolean) => void
  open: boolean
  pending: boolean
  returnFocus?: RefObject<HTMLElement | null>
  title: string
}) {
  async function confirm(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault()
    if (!pending && !confirmDisabled && await onConfirm()) onOpenChange(false)
  }

  const titleId = useId()
  const form = useRef<HTMLFormElement>(null)
  useLayoutEffect(() => {
    if (!open) return
    const trigger = returnFocus?.current ?? document.activeElement
    form.current?.focus({ preventScroll: true })
    form.current?.scrollIntoView({ block: 'nearest' })
    return () => {
      if (trigger instanceof HTMLElement && trigger.isConnected) trigger.focus({ preventScroll: true })
    }
  }, [open, returnFocus])

  if (!open) return null
  return (
    <form
      aria-labelledby={titleId}
      className="request-inline-panel grid gap-2 text-sm [overflow-wrap:anywhere]"
      onKeyDown={(event) => {
        if (event.key === 'Escape') {
          event.preventDefault()
          if (!pending) onOpenChange(false)
        }
      }}
      onSubmit={(event) => void confirm(event)}
      ref={form}
      tabIndex={-1}
    >
      <h2 className="font-semibold" id={titleId}>{title}</h2>
      {children}
      <div className="flex flex-wrap justify-end gap-2">
        <Button disabled={pending} onClick={() => onOpenChange(false)} size="sm" type="button" variant="ghost">Cancel</Button>
        <Button disabled={pending || confirmDisabled} size="sm" type="submit" variant={destructive ? 'destructive' : 'default'}>
          {pending && <LoaderCircle className="animate-spin" />}
          {confirmLabel}
        </Button>
      </div>
    </form>
  )
}
