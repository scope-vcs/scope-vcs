import { Button } from '@/components/ui/button'
import { X } from 'lucide-react'
import { useLayoutEffect, useRef, type ReactNode } from 'react'

export function PopOut({ children, label, onOpenChange, open }: {
  children: ReactNode
  label: string
  onOpenChange: (open: boolean) => void
  open: boolean
}) {
  const dialogRef = useRef<HTMLDialogElement>(null)

  useLayoutEffect(() => {
    const dialog = dialogRef.current
    const reservedSpace = dialog?.parentElement
    if (!open || !dialog || !reservedSpace) return
    reservedSpace.style.height = `${reservedSpace.offsetHeight}px`
    dialog.showModal()
    return () => {
      dialog.close()
      reservedSpace.style.height = ''
    }
  }, [open])

  return (
    <div>
      <dialog
        aria-label={open ? label : undefined}
        className="group/pop-out static block w-full bg-transparent text-inherit backdrop:bg-background/80 backdrop:backdrop-blur-sm open:fixed open:inset-0 open:m-auto open:h-fit open:max-h-[calc(100dvh-2rem)] open:w-fit open:max-w-[calc(100vw-2rem)] open:overflow-hidden open:overscroll-contain open:rounded-lg open:bg-background open:text-foreground open:shadow-[var(--shadow-pop)] open:ring-1 open:ring-[var(--border-strong)]"
        closedby="any"
        onClose={(event) => {
          if (!event.currentTarget.open) onOpenChange(false)
        }}
        onKeyDown={(event) => {
          if (open && event.key === 'Escape') event.stopPropagation()
        }}
        ref={dialogRef}
        role={open ? undefined : 'none'}
      >
        <div className="hidden h-11 items-center justify-between gap-2 pr-2 pl-4 group-open/pop-out:flex">
          <span className="min-w-0 truncate text-sm font-semibold">{label}</span>
          <Button aria-label={`Close enlarged ${label}`} onClick={() => onOpenChange(false)} size="icon-sm" type="button" variant="ghost">
            <X />
          </Button>
        </div>
        {children}
      </dialog>
    </div>
  )
}
