import { Button } from '@/components/ui/button'
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from '@/components/ui/tooltip'
import { cn } from '@/lib/utils'
import { Check, Copy } from 'lucide-react'
import { copyText, useCopiedFlag } from '@/lib/clipboard'

export function CopyableCodeBlock({
  className,
  copyLabel = 'Copy',
  onCopy,
  value,
}: {
  className?: string
  copyLabel?: string
  onCopy?: () => void
  value: string
}) {
  const [copied, setCopied] = useCopiedFlag(1200)

  async function copyToClipboard() {
    if (!(await copyText(value))) return
    setCopied(true)
    onCopy?.()
  }

  return (
    <div
      className={cn(
        'relative flex min-h-11 items-center rounded-md bg-[var(--terminal-surface)] text-[var(--terminal-foreground)]',
        className,
      )}
    >
      <pre className="min-w-0 flex-1 overflow-x-auto whitespace-pre-wrap break-words px-3 py-2 pr-12 font-mono text-xs leading-5 max-[360px]:pl-2 max-[360px]:text-[11px] max-[360px]:tracking-tight [overflow-wrap:anywhere]">
        <code>{value}</code>
      </pre>
      <TooltipProvider>
        <Tooltip>
          <TooltipTrigger asChild>
            <Button
              aria-label={copied ? 'Copied' : copyLabel}
              className="absolute inset-y-0 right-2 my-auto pointer-coarse:right-0 pointer-coarse:w-11 bg-current/10 text-inherit hover:bg-current/20 focus-visible:outline-current"
              onClick={() => void copyToClipboard()}
              size="icon-sm"
              type="button"
            >
              {copied ? <Check className="size-3.5" /> : <Copy className="size-3.5" />}
            </Button>
          </TooltipTrigger>
          <TooltipContent>{copied ? 'Copied' : copyLabel}</TooltipContent>
        </Tooltip>
      </TooltipProvider>
    </div>
  )
}
