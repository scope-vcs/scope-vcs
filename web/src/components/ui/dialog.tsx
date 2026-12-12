"use client"

import * as React from "react"
import * as DialogPrimitive from "@radix-ui/react-dialog"
import { X } from "lucide-react"

import { Button } from "@/components/ui/button"
import { cn } from "@/lib/utils"

export function withSlot<C extends React.ElementType>(Component: C, slot: string, base?: string) {
  const Element: React.ElementType = Component
  function Slotted({ className, ...props }: { className?: string }) {
    return <Element data-slot={slot} className={base === undefined ? className : cn(base, className)} {...props} />
  }
  return Slotted as (props: React.ComponentProps<C>) => React.ReactElement
}

export const overlayClass = "fixed inset-0 z-50 bg-background/80 backdrop-blur-sm"
export const titleClass = "text-base font-semibold leading-6"
export const descriptionClass = "text-sm leading-5 text-muted-foreground"

const Dialog = withSlot(DialogPrimitive.Root, "dialog")
const DialogTrigger = withSlot(DialogPrimitive.Trigger, "dialog-trigger")
const DialogOverlay = withSlot(DialogPrimitive.Overlay, "dialog-overlay", overlayClass)
const DialogHeader = withSlot("div", "dialog-header", "grid gap-1.5 pr-8 text-left")
const DialogTitle = withSlot(DialogPrimitive.Title, "dialog-title", titleClass)
const DialogDescription = withSlot(DialogPrimitive.Description, "dialog-description", descriptionClass)

function clearsSearchFirst(event: KeyboardEvent) {
  const target = event.target
  return target instanceof HTMLInputElement && target.type === "search" && target.value !== ""
}

function DialogContent({
  children,
  className,
  closeLabel = "Close",
  onEscapeKeyDown,
  ...props
}: React.ComponentProps<typeof DialogPrimitive.Content> & { closeLabel?: string }) {
  return (
    <DialogPrimitive.Portal data-slot="dialog-portal">
      <DialogOverlay />
      <DialogPrimitive.Content
        data-slot="dialog-content"
        className={cn(
          "fixed top-1/2 left-1/2 z-50 grid max-h-[calc(100dvh-2rem)] w-[calc(100%-2rem)] max-w-[580px] -translate-x-1/2 -translate-y-1/2 content-start gap-4 overflow-y-auto overscroll-contain rounded-lg border border-[var(--border-strong)] bg-popover p-4 text-sm text-popover-foreground shadow-[var(--shadow-pop)] outline-none sm:p-6",
          className
        )}
        onEscapeKeyDown={(event) => {
          if (clearsSearchFirst(event)) event.preventDefault()
          onEscapeKeyDown?.(event)
        }}
        {...props}
      >
        {children}
        <DialogPrimitive.Close asChild>
          <Button
            aria-label={closeLabel}
            className="absolute top-3 right-3 text-muted-foreground sm:top-4 sm:right-4"
            size="icon-sm"
            type="button"
            variant="ghost"
          >
            <X className="size-4" />
          </Button>
        </DialogPrimitive.Close>
      </DialogPrimitive.Content>
    </DialogPrimitive.Portal>
  )
}

export {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
}
