import DOMPurify from 'dompurify'
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import {
  PLAIN_SOURCE_LINE_HEIGHT_PX,
  splitPlainSourceChunks,
} from './plain-source-chunks'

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
  source,
}: {
  highlightedHtml: string | null
  source: string
}) {
  const [readyHtml, setReadyHtml] = useState<string | null>(null)

  useEffect(() => {
    if (highlightedHtml === null || readyHtml === highlightedHtml) return
    let secondFrameId: number | undefined
    let timerId: ReturnType<typeof setTimeout> | undefined
    const firstFrameId = requestAnimationFrame(() => {
      secondFrameId = requestAnimationFrame(() => {
        timerId = setTimeout(() => {
          setReadyHtml(highlightedHtml)
        }, 0)
      })
    })
    return () => {
      cancelAnimationFrame(firstFrameId)
      if (secondFrameId !== undefined) cancelAnimationFrame(secondFrameId)
      if (timerId !== undefined) clearTimeout(timerId)
    }
  }, [highlightedHtml, readyHtml])

  if (highlightedHtml !== null && readyHtml === highlightedHtml) {
    return <PrerenderedCode html={highlightedHtml} />
  }

  return <PlainSourceCode source={source} />
}

function PlainSourceCode({ source }: { source: string }) {
  const chunks = useMemo(() => splitPlainSourceChunks(source), [source])
  return (
    <pre className="min-h-full overflow-x-auto bg-background p-5 font-mono text-xs leading-5 whitespace-pre text-foreground sm:p-7">
      <code>
        {chunks === null
          ? source
          : chunks.map((chunk) => (
              <span
                className="block"
                key={chunk.offset}
                style={
                  chunk.offset > 0
                    ? {
                        containIntrinsicBlockSize: `auto ${chunk.lines * PLAIN_SOURCE_LINE_HEIGHT_PX}px`,
                        contentVisibility: 'auto',
                      }
                    : undefined
                }
              >
                {chunk.text}
              </span>
            ))}
      </code>
    </pre>
  )
}

function PrerenderedCode({ html }: { html: string }) {
  const containerRef = useRef<HTMLDivElement>(null)

  useLayoutEffect(() => {
    if (containerRef.current) mountPrerenderedCode(containerRef.current, html)
  }, [html])

  return (
    <div
      className="min-h-full bg-background p-5 sm:p-7"
      ref={containerRef}
    />
  )
}
