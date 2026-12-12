import { cn } from '@/lib/utils'
import { scopeBrand } from '@/lib/brand'

const logoStyle = 'block shrink-0 bg-foreground mask-contain mask-no-repeat forced-colors:bg-[CanvasText] forced-colors:forced-color-adjust-none'

export function ScopeLogo({ className }: { className?: string }) {
  return (
    <span
      aria-label="Scope"
      role="img"
      className={cn(logoStyle, 'aspect-[93.3617/24] h-6', className)}
      style={{ maskImage: `url(${scopeBrand.lockup})` }}
    />
  )
}

export function ScopeMark({ className }: { className?: string }) {
  return (
    <span
      aria-hidden
      className={cn(logoStyle, 'size-5', className)}
      style={{ maskImage: `url(${scopeBrand.mark})` }}
    />
  )
}
