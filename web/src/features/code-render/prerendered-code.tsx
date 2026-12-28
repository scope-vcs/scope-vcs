import { CodeLines, codeLineStyle } from '../../components/code-lines'
import { useHydrated } from '../../lib/use-hydrated'
import DOMPurify from 'dompurify'
import { useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from 'react'
import { sourceBlocks } from './source-blocks'

const NEVER_IDLE_PAGE_WAIT_MS = 100
const NO_IDLE_CALLBACK_WAIT_MS = 32

export function mountPrerenderedCode(container: HTMLElement, html: string) {
  const fragment = DOMPurify.sanitize(html, {
    RETURN_DOM_FRAGMENT: true,
  })
  const host = document.createElement('diffs-container')
  const root = host.attachShadow({ mode: 'open' })
  const syntax = document.createElement('style')
  syntax.textContent = ['ff678d', 'ffa359', '08c0ef', '5ecc71', '9d6afb', 'd568ea', '68cdf2']
    .map((hex, index) => `[data-line] span[style*="--diffs-token-dark:#${hex}"] {
      color: var(--syntax-${index}, light-dark(var(--diffs-token-light), var(--diffs-token-dark))) !important;
    }`).join('\n')
  for (const line of fragment.querySelectorAll<HTMLElement>('[data-line]')) {
    const style = codeLineStyle(line.textContent.length)
    if (style) Object.assign(line.style, style)
  }
  root.replaceChildren(fragment, syntax)
  container.replaceChildren(host)
  return { host, root }
}

export function CodeSourceView({
  highlightedHtml,
  source,
}: {
  highlightedHtml: string | null
  source: string
}) {
  return highlightedHtml === null
    ? <PlainCode source={source} />
    : <PrerenderedCode html={highlightedHtml} source={source} />
}

function PlainCode({ source }: { source: string }) {
  const codeRef = useRef<HTMLElement>(null)
  const blocks = useMemo(() => sourceBlocks(source), [source])
  const long = blocks.length > 1

  useLayoutEffect(() => codeRef.current && long ? layOutSkippedBlocksWhenIdle(codeRef.current) : undefined, [blocks, long])

  return (
    <pre className="min-h-full overflow-x-auto bg-background p-5 font-mono text-xs leading-5 whitespace-pre text-foreground sm:p-7">
      <code className={long ? 'block w-max min-w-full' : undefined} ref={codeRef}>
        {blocks.map((block) => (
          <span
            className={long ? 'block w-max [content-visibility:auto]' : undefined}
            key={block.start}
            style={long ? { containIntrinsicBlockSize: `auto calc(${block.lineCount} * 1lh)` } : undefined}
          >
            <CodeLines text={block.text} />
          </span>
        ))}
      </code>
    </pre>
  )
}

function layOutSkippedBlocksWhenIdle(code: HTMLElement) {
  const blocks = [...code.children] as HTMLElement[]
  const lastBlockForSafariSelectAll = blocks.slice(-1)
  const waiting = [...blocks.slice(0, -1).reverse(), ...lastBlockForSafariSelectAll]
  let stopped = false
  const showNext = () => {
    const block = stopped ? undefined : waiting.pop()
    if (!block) return
    block.style.contentVisibility = 'visible'
    whenIdle(showNext)
  }
  whenIdle(showNext)
  return () => {
    stopped = true
    for (const block of blocks) block.style.contentVisibility = ''
  }
}

function whenIdle(task: () => void) {
  if (typeof window.requestIdleCallback === 'function') window.requestIdleCallback(task, { timeout: NEVER_IDLE_PAGE_WAIT_MS })
  else window.setTimeout(task, NO_IDLE_CALLBACK_WAIT_MS)
}

function PrerenderedCode({ html, source }: { html: string; source: string }) {
  const containerRef = useRef<HTMLDivElement>(null)
  const hydrated = useHydrated()
  const [plainUntilSanitized] = useState(() => hydrated ? null : source)

  useLayoutEffect(() => {
    if (containerRef.current) mountPrerenderedCode(containerRef.current, html)
  }, [html])

  return (
    <div className="prerendered-code min-h-full" ref={containerRef}>
      {plainUntilSanitized !== null && <ServerRenderedCode source={plainUntilSanitized} />}
    </div>
  )
}

function ServerRenderedCode({ source }: { source: string }) {
  const digits = String(source.split('\n').length).length
  return <pre className="plain-code" style={{ '--line-digits': digits } as CSSProperties}><CodeLines text={`${source}\n`} /></pre>
}
