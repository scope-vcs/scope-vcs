import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { useRef, useState, type ComponentProps, type ReactElement, type RefObject } from 'react'

export function RequestTitleTooltip({
  children,
  disabled = false,
  side,
  title,
}: {
  children: (titleRef: RefObject<HTMLSpanElement | null>) => ReactElement
  disabled?: boolean
  side?: ComponentProps<typeof TooltipContent>['side']
  title: string
}) {
  const titleRef = useRef<HTMLSpanElement>(null)
  const [open, setOpen] = useState(false)
  function openWhenTruncated(next: boolean) {
    const element = titleRef.current
    setOpen(next && !disabled && element !== null && (element.scrollWidth > element.clientWidth || element.scrollHeight > element.clientHeight))
  }
  return (
    <Tooltip onOpenChange={openWhenTruncated} open={open && !disabled}>
      <TooltipTrigger asChild>{children(titleRef)}</TooltipTrigger>
      <TooltipContent align="start" className="max-w-80 break-words" side={side}>
        {title}
      </TooltipContent>
    </Tooltip>
  )
}
