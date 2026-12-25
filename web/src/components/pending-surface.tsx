import { TextSkeleton, type TextSkeletonLength } from '@/components/ui/skeleton'
import { useHydrated } from '@/lib/use-hydrated'
import { perPage } from '@/lib/page-state'
import { cn } from '@/lib/utils'
import { useRouter } from '@tanstack/react-router'
import { createContext, use, useCallback, useEffect, useState, type CSSProperties, type ReactNode } from 'react'
import { enterRef } from './entrance'

const DEFAULT_ROWS: { id: string; length: TextSkeletonLength }[] = [
  { id: 'primary', length: 'long' },
  { id: 'secondary', length: 'medium' },
  { id: 'tertiary', length: 'xlong' },
  { id: 'quaternary', length: 'long' },
]

const NestedSurface = createContext(false)

const SLOW_AFTER_MS = 8_000

type PagePending = { navigation: { key: string; since: number } | null; firstLoadResolved: boolean }

const pagePending = perPage((): PagePending => ({ navigation: null, firstLoadResolved: false }))

function navigationSince(router: NonNullable<ReturnType<typeof useRouter>>) {
  const { href, state } = router.state.location
  const key = state.__TSR_key ?? href
  const page = pagePending()
  if (page.navigation?.key !== key) page.navigation = { key, since: Date.now() }
  return page.navigation.since
}

export function PendingSurface({
  children,
  className,
  label = 'Loading page',
  onRetry,
}: {
  children?: ReactNode
  className?: string
  label?: string
  onRetry?: () => void
}) {
  const nested = use(NestedSurface)
  const hydrated = useHydrated()
  const router = useRouter()
  const [routeFallback] = useState(() => router.state.status === 'pending')
  const firstLoad = useFirstLoadReveal()
  const [since] = useState(() => routeFallback ? navigationSince(router) : Date.now())
  const [slow, restartSlow] = useSlow(!nested, since)
  const retryLoad = onRetry ?? (routeFallback ? () => void router.invalidate() : undefined)
  const retry = retryLoad && (() => {
    restartSlow()
    retryLoad()
  })
  return (
    <NestedSurface value>
      {nested ? null : (
        <output className="sr-only">{slow ? `${label}. Still loading.` : label}</output>
      )}
      <div
        aria-busy="true"
        className={cn(
          'relative block min-h-full w-full',
          firstLoad ? firstLoad.className : ['scope-pending-enter', hydrated && !routeFallback && 'scope-pending-delayed'],
          className,
        )}
        data-slot="pending-surface"
        style={firstLoad?.style}
        ref={firstLoad ? undefined : enterRef}
      >
        {slow ? <SlowNote label={label} onRetry={retry} /> : null}
        {children ?? <DefaultPageSkeleton />}
      </div>
    </NestedSurface>
  )
}

const FIRST_LOAD_DELAY_MS = 900

export function endFirstLoad() {
  pagePending().firstLoadResolved = true
}

type FirstLoadReveal = { className: string; style?: CSSProperties; hidden: boolean }

export function useFirstLoadReveal(): FirstLoadReveal | null {
  const hydrated = useHydrated()
  const [reveal] = useState((): FirstLoadReveal | null => {
    if (!hydrated) return { className: FIRST_LOAD_REVEAL, hidden: true }
    if (pagePending().firstLoadResolved) return null
    const remaining = FIRST_LOAD_DELAY_MS - performance.now()
    return remaining > 0
      ? { className: FIRST_LOAD_REVEAL, style: { animationDelay: `${remaining}ms` }, hidden: true }
      : { className: '', hidden: false }
  })
  return reveal
}

const FIRST_LOAD_REVEAL = 'scope-pending-enter scope-pending-first-load'

function useSlow(enabled: boolean, since: number) {
  const [startedAt, setStartedAt] = useState(since)
  const [slow, setSlow] = useState(false)
  useEffect(() => {
    if (!enabled || slow) return
    const timer = window.setTimeout(
      () => setSlow(true),
      Math.max(0, SLOW_AFTER_MS - (Date.now() - startedAt)),
    )
    return () => window.clearTimeout(timer)
  }, [enabled, slow, startedAt])
  const restart = useCallback(() => {
    setSlow(false)
    setStartedAt(Date.now())
  }, [])
  return [slow, restart] as const
}

function SlowNote({ label, onRetry }: { label: string; onRetry?: () => void }) {
  return (
    <div className="absolute right-3 top-3 z-10 flex items-center gap-2 rounded-md border border-border bg-background/95 px-2.5 py-1 text-xs text-muted-foreground shadow-sm">
      <span>Still loading</span>
      {onRetry ? (
        <>
          <span aria-hidden="true">·</span>
          <button
            aria-label={`Retry ${label.charAt(0).toLowerCase()}${label.slice(1)}`}
            className="rounded font-medium text-foreground underline-offset-2 hover:underline focus-visible:outline-2 focus-visible:outline-ring"
            onClick={onRetry}
            type="button"
          >
            Retry
          </button>
        </>
      ) : null}
    </div>
  )
}

function DefaultPageSkeleton() {
  return (
    <div className="py-8 lg:py-10">
      <TextSkeleton length="medium" size="heading" />
      <TextSkeleton className="mt-3" length="long" />
      <div className="mt-8 divide-y divide-border border-y border-border">
        {DEFAULT_ROWS.map((row) => (
          <div className="py-5" key={row.id}>
            <TextSkeleton length={row.length} />
            <TextSkeleton className="mt-2" length="medium" size="meta" />
          </div>
        ))}
      </div>
    </div>
  )
}
