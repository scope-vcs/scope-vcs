import { useRouter } from '@tanstack/react-router'
import { createElement, useCallback, useLayoutEffect, useMemo, useRef, type MouseEvent, type ReactNode } from 'react'
import { followMarkdownLink } from '@/components/markdown-link'
import { mainScrollContainer } from '@/components/main-content'
import { useCachedResource, useRetryOnReconnect } from '@/lib/use-cached-resource'
import { useHydrated } from '@/lib/use-hydrated'
import { cn } from '@/lib/utils'
import { browserDrawer, drawMarkdownDocument } from './draw-markdown-document'
import { isLongForPage, isLongForWebsite, type DrawnNode, type MarkdownDocument, type MarkdownDrawing } from './markdown-drawing'
import { markdownDrawingKey, markdownDrawingResource } from './markdown-drawing-resource'

type Drawn = Extract<MarkdownDrawing, { kind: 'drawn' }>
type ShownMarkdown = Drawn | 'plain' | 'in place'

export function useMarkdownDrawing({ repository, source }: MarkdownDocument): ShownMarkdown {
  const { markdownPath, owner, repo, version } = repository ?? {}
  const { request, update } = version ?? {}
  const document = useMemo<MarkdownDocument>(() => ({
    repository: markdownPath && owner && repo ? { markdownPath, owner, repo, version: { request, update } } : undefined,
    source,
  }), [markdownPath, owner, repo, request, source, update])
  const identity = useMemo(() => markdownDrawingKey(document), [document])
  const hydrated = useHydrated()
  const long = useMemo(() => hydrated ? isLongForPage(source, browserDrawer().loaded()) : isLongForWebsite(source), [hydrated, source])
  const load = useCallback((signal: AbortSignal) => drawMarkdownDocument(document, signal), [document])
  const { pending, value } = markdownDrawingResource.getSnapshot(identity)
  const waits = long || pending || value?.kind === 'late'
  const drawing = useCachedResource({
    enabled: hydrated && waits,
    fallbackError: 'This text could not be formatted.',
    identity,
    load,
    resource: markdownDrawingResource,
  })
  useRetryOnReconnect(drawing)
  const shown = drawing.value?.kind === 'drawn' ? drawing.value : drawing.value || waits ? 'plain' : 'in place'
  useAddressedHeading(shown)
  return shown
}

export function DrawnMarkdown({ attachment, className, drawing: { parts } }: {
  attachment?: (id: string, label: string) => ReactNode
  className?: string
  drawing: Drawn
}) {
  const router = useRouter()
  const followLink = (event: MouseEvent) => {
    const link = (event.target as Element).closest('a')
    if (!link || !event.currentTarget.contains(link)) return
    const { download, target } = link
    followMarkdownLink(event, {
      download: link.hasAttribute('download') && (download || true),
      href: link.getAttribute('href') ?? '',
      target: target || undefined,
    }, router)
  }
  const [only] = parts
  if (only && 'html' in only && parts.length === 1) {
    return <div className={cn(className)} dangerouslySetInnerHTML={{ __html: only.html }} onClick={followLink} />
  }
  return createElement('div', { className: cn(className), onClick: followLink }, ...parts.map((part, index) => 'html' in part
    ? createElement('div', {
        className: cn('contents', index === 0 && '[&>:first-child]:mt-0', index === parts.length - 1 && '[&>:last-child]:mb-0'),
        dangerouslySetInnerHTML: { __html: part.html },
      })
    : shownNode(part.node, attachment)))
}

function shownNode(node: DrawnNode, attachment: ((id: string, label: string) => ReactNode) | undefined): ReactNode {
  if (typeof node === 'string') return node
  if ('attachment' in node) return attachment?.(node.attachment, node.label)
  return createElement(node.tag, node.props, ...node.children.map((child) => shownNode(child, attachment)))
}

function useAddressedHeading(shown: ShownMarkdown) {
  const wasPlain = useRef(false)
  useLayoutEffect(() => {
    const cameLate = wasPlain.current && shown !== 'plain'
    wasPlain.current = shown === 'plain'
    if (!cameLate || window.scrollY > 0 || (mainScrollContainer()?.scrollTop ?? 0) > 0) return
    document.querySelector(':target, #' + CSS.escape(window.location.hash.slice(1) || 'none'))?.scrollIntoView()
  }, [shown])
}
