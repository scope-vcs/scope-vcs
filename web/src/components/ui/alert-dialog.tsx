"use client"

import * as React from "react"
import * as AlertDialogPrimitive from "@radix-ui/react-alert-dialog"

import { Button } from "@/components/ui/button"
import { descriptionClass, overlayClass, titleClass, withSlot } from "@/components/ui/dialog"
import { cn } from "@/lib/utils"

const AlertDialog = withSlot(AlertDialogPrimitive.Root, "alert-dialog")
const AlertDialogHeader = withSlot("div", "alert-dialog-header", "grid gap-1.5 text-left")
const AlertDialogFooter = withSlot("div", "alert-dialog-footer", "flex flex-col-reverse gap-2 sm:flex-row sm:justify-end")
const AlertDialogTitle = withSlot(AlertDialogPrimitive.Title, "alert-dialog-title", titleClass)
const AlertDialogDescription = withSlot(AlertDialogPrimitive.Description, "alert-dialog-description", descriptionClass)

function AlertDialogContent({
  className,
  ...props
}: React.ComponentProps<typeof AlertDialogPrimitive.Content>) {
  return (
    <AlertDialogPrimitive.Portal data-slot="alert-dialog-portal">
      <AlertDialogPrimitive.Overlay data-slot="alert-dialog-overlay" className={overlayClass} />
      <AlertDialogPrimitive.Content
        data-slot="alert-dialog-content"
        className={cn(
          "fixed top-1/2 left-1/2 z-50 grid w-[calc(100%-2rem)] max-w-[520px] -translate-x-1/2 -translate-y-1/2 gap-5 rounded-lg border border-[var(--border-strong)] bg-popover p-6 text-popover-foreground shadow-[var(--shadow-pop)] outline-none",
          className
        )}
        {...props}
      />
    </AlertDialogPrimitive.Portal>
  )
}

function AlertDialogCancel({
  className,
  size = "default",
  ...props
}: React.ComponentProps<typeof AlertDialogPrimitive.Cancel> &
  Pick<React.ComponentProps<typeof Button>, "size">) {
  return (
    <Button variant="secondary" size={size} asChild>
      <AlertDialogPrimitive.Cancel
        data-slot="alert-dialog-cancel"
        className={cn(className)}
        {...props}
      />
    </Button>
  )
}

export {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
}
