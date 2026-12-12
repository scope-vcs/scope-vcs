import * as React from "react"
import { Slot } from "@radix-ui/react-slot"
import { cn } from "../../lib/utils"

function Button({
  className,
  variant = "default",
  size = "default",
  asChild = false,
  ...props
}: React.ComponentProps<"button"> &
  ButtonVariantProps & {
    asChild?: boolean
}) {
  const Comp = asChild ? Slot : "button"

  return (
    <Comp
      data-slot="button"
      data-variant={variant}
      data-size={size}
      className={buttonVariants({ variant, size, className })}
      {...props}
    />
  )
}

export { Button }

const base = "group/button inline-flex shrink-0 items-center justify-center rounded-md border border-transparent bg-clip-padding text-sm font-medium whitespace-nowrap transition-[color,background-color,border-color,box-shadow,transform,opacity] select-none focus-visible:border-ring focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring active:not-aria-[haspopup]:translate-y-px disabled:pointer-events-none disabled:cursor-not-allowed disabled:opacity-45 aria-invalid:border-destructive aria-invalid:outline-destructive/60 [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-4"

const variants = {
  default: "bg-primary text-primary-foreground shadow-[var(--shadow-card)] hover:bg-primary/90",
  secondary: "border-border bg-secondary text-secondary-foreground shadow-[var(--shadow-card)] hover:bg-muted aria-expanded:bg-muted aria-expanded:text-secondary-foreground",
  ghost: "hover:bg-muted hover:text-foreground aria-expanded:bg-muted aria-expanded:text-foreground dark:hover:bg-muted/50",
  destructive: "bg-danger/10 text-danger hover:bg-danger/20 focus-visible:border-danger/40 dark:bg-danger/20 dark:hover:bg-danger/30",
  success: "bg-success text-success-foreground shadow-[var(--shadow-card)] hover:bg-success-strong focus-visible:border-success-border",
} as const

const sizes = {
  default: "h-9 gap-1.5 px-3 has-data-[icon=inline-end]:pr-2 has-data-[icon=inline-start]:pl-2",
  sm: "h-8 gap-1.5 px-2.5 text-sm has-data-[icon=inline-end]:pr-1.5 has-data-[icon=inline-start]:pl-1.5 [&_svg:not([class*='size-'])]:size-3.5",
  "icon-xs": "size-6 rounded-sm [&_svg:not([class*='size-'])]:size-3",
  "icon-sm": "size-8",
} as const

type ButtonVariant = keyof typeof variants
type ButtonSize = keyof typeof sizes
export type ButtonVariantProps = { variant?: ButtonVariant; size?: ButtonSize }

export function buttonVariants({
  variant = "default",
  size = "default",
  className,
}: ButtonVariantProps & { className?: string } = {}) {
  return cn(base, variants[variant], sizes[size], className)
}
