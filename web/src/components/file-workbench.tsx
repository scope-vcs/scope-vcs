import { ChevronDown } from 'lucide-react'
import { displayRouteFilePath } from '@/lib/route-file'
import { useId, useState, type CSSProperties, type ReactNode } from 'react'
import { PaneResizeHandle } from './pane-resize-handle'
import { cn } from '@/lib/utils'
import {
  clampFilePaneWidth,
  filePaneKeyboardWidth,
  FILE_PANE_DEFAULT_WIDTH,
  FILE_PANE_MIN_WIDTH,
  FILE_PANE_MAX_WIDTH,
} from './file-workbench-width'

export function FileWorkbench({
  children,
  mobileLabel = 'Files',
  selectedPath,
  navigationOpen,
  onNavigationOpenChange,
  className,
}: {
  children: [ReactNode, ReactNode]
  mobileLabel?: string
  selectedPath: string | null
  navigationOpen: boolean
  onNavigationOpenChange: (open: boolean) => void
  className?: string
}) {
  const [navigator, content] = children
  const [width, setWidth] = useState(FILE_PANE_DEFAULT_WIDTH)
  const navigatorId = useId()
  return (
    <div
      className={cn(
        'flex min-h-0 min-w-0 flex-col lg:grid lg:grid-cols-[var(--file-pane-width)_1px_minmax(0,1fr)] lg:grid-rows-[minmax(0,1fr)]',
        className,
      )}
      style={{ '--file-pane-width': `${width}px` } as CSSProperties}
    >
      <button
        aria-controls={navigatorId}
        aria-expanded={navigationOpen}
        className="flex min-h-10 w-full min-w-0 shrink-0 items-center gap-2 bg-muted/50 px-3 text-left text-xs hover:bg-muted focus-visible:outline-offset-[-2px] lg:hidden"
        onClick={() => onNavigationOpenChange(!navigationOpen)}
        title={selectedPath ? displayRouteFilePath(selectedPath) : undefined}
        type="button"
      >
        <span className="font-medium">{mobileLabel}</span>
        <ChevronDown
          className={cn('ml-auto size-4 shrink-0 text-muted-foreground transition-transform', navigationOpen && 'rotate-180')}
        />
      </button>
      <div
        className={cn(
          'min-h-0 min-w-0 flex-1 overflow-auto lg:block',
          !navigationOpen && 'hidden',
        )}
        id={navigatorId}
      >
        {navigator}
      </div>
      <PaneResizeHandle
        className="hidden lg:block"
        controls={navigatorId}
        label="File pane width"
        max={FILE_PANE_MAX_WIDTH}
        min={FILE_PANE_MIN_WIDTH}
        onDrag={(distance) => setWidth(clampFilePaneWidth(width + distance))}
        onKey={(key) => {
          const next = filePaneKeyboardWidth(width, key)
          if (next === null) return false
          setWidth(next)
          return true
        }}
        width={width}
      />
      <div className={cn('min-h-0 min-w-0 flex-1', navigationOpen && 'max-lg:hidden')}>{content}</div>
    </div>
  )
}
