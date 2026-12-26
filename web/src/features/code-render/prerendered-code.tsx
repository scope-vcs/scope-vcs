import { CodeLines, codeLineStyle } from '@/components/code-lines'
import { useHydrated } from '@/lib/use-hydrated'
import DOMPurify from 'dompurify'
import { useLayoutEffect, useRef, useState, type CSSProperties } from 'react'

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
  return highlightedHtml === null ? (
    <pre className="min-h-full overflow-x-auto bg-background p-5 font-mono text-xs leading-5 whitespace-pre text-foreground sm:p-7">
      <code>{source}</code>
    </pre>
  ) : (
    <PrerenderedCode html={highlightedHtml} source={source} />
  )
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
