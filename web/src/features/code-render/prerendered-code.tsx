import { createBoundedCache } from '../../lib/bounded-cache'
import { onViewerChange } from '../../lib/viewer-state'
import DOMPurify from 'dompurify'
import { useLayoutEffect, useRef } from 'react'

const PLAIN_BLOCK_LINES = 100
const RECENT_PRERENDERED_MAX_ENTRIES = 4
const RECENT_PRERENDERED_MAX_CHARS = 2 * 1024 * 1024

export function mountPrerenderedCode(container: HTMLElement, html: string) {
  const fragment = DOMPurify.sanitize(html, {
    RETURN_DOM_FRAGMENT: true,
  })
  const host = document.createElement('diffs-container')
  const root = host.attachShadow({ mode: 'open' })
  root.replaceChildren(fragment)
  container.replaceChildren(host)
  return { host, root }
}

export function CodeSourceView({
  highlightedHtml,
  pending = false,
  source,
}: {
  pending?: boolean
  highlightedHtml: string | null
  source: string
}) {
  if (highlightedHtml !== null) return <PrerenderedCode html={highlightedHtml} />
  if (pending) {
    const digits = String(countLines(source)).length
    return (
      <pre
        className="min-h-full bg-background py-1.5 pr-2 font-mono text-xs leading-5 wrap-anywhere whitespace-pre-wrap text-foreground [tab-size:2]"
        style={{ paddingLeft: `calc(${digits}ch + 30px)` }}
      >
        {plainSourceBlocks(source, true)}
      </pre>
    )
  }
  return (
    <pre className="min-h-full overflow-x-auto bg-background p-5 font-mono text-xs leading-5 whitespace-pre text-foreground sm:p-7">
      {plainSourceBlocks(source, false)}
    </pre>
  )
}

function countLines(source: string) {
  let lines = 1
  for (let index = source.indexOf('\n'); index !== -1; index = source.indexOf('\n', index + 1)) {
    lines += 1
  }
  return lines
}

function plainSourceBlocks(source: string, wrapped: boolean) {
  const blockClass = wrapped
    ? 'block [contain-intrinsic-block-size:auto_100lh] [content-visibility:auto]'
    : 'block min-w-max [contain-intrinsic-block-size:auto_100lh] [content-visibility:auto]'
  const blocks = []
  let start = 0
  let lines = 0
  for (let end = source.indexOf('\n'); end !== -1; end = source.indexOf('\n', end + 1)) {
    if (++lines < PLAIN_BLOCK_LINES) continue
    blocks.push(
      <code key={start} className={blockClass}>
        {source.slice(start, end + 1)}
      </code>,
    )
    start = end + 1
    lines = 0
  }
  if (blocks.length === 0) return <code>{source}</code>
  if (start < source.length) blocks.push(<code key={start} className="block">{source.slice(start)}</code>)
  return blocks
}

type CachedPrerenderedHost<Host> = {
  host: Host
  chars: number
}

export function createPrerenderedHostCache<Host extends { isConnected: boolean }>(options?: {
  maxEntries?: number
  maxChars?: number
}) {
  const cache = createBoundedCache<string, CachedPrerenderedHost<Host>>({
    maxEntries: options?.maxEntries ?? RECENT_PRERENDERED_MAX_ENTRIES,
    maxWeight: options?.maxChars ?? RECENT_PRERENDERED_MAX_CHARS,
    weightOf: (entry) => entry.chars,
  })
  return {
    clear: () => cache.clear(),
    getDetached(html: string) {
      const entry = cache.get(html)
      return entry && !entry.host.isConnected ? entry.host : undefined
    },
    remember(html: string, host: Host) {
      cache.set(html, { host, chars: html.length })
    },
  }
}

const recentSources = createPrerenderedHostCache<HTMLElement>()
onViewerChange(() => recentSources.clear())

function PrerenderedCode({ html }: { html: string }) {
  const containerRef = useRef<HTMLDivElement>(null)

  useLayoutEffect(() => {
    const container = containerRef.current
    if (!container) return
    const cached = recentSources.getDetached(html)
    if (cached) {
      container.replaceChildren(cached)
    } else {
      const { host } = mountPrerenderedCode(container, html)
      recentSources.remember(html, host)
    }
    return () => container.replaceChildren()
  }, [html])

  return (
    <div
      className="prerendered-code min-h-full"
      ref={containerRef}
      suppressHydrationWarning
    />
  )
}
