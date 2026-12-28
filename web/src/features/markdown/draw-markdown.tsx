import { isValidElement, type ComponentProps, type ReactElement, type ReactNode } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { buildMarkdownComponents, MarkdownAnchor } from '../../components/markdown-components'
import { repositoryMarkdownOptions } from '../../components/repository-markdown-options'
import { drawSafeMarkdown, type SafeMarkdownOptions } from '../../components/safe-markdown'
import { requestMarkdownComponents } from '../requests/discussion/request-markdown-components'
import type { DrawnNode, DrawnPart, MarkdownDocument, MarkdownDrawing } from './markdown-drawing'

const LARGEST_DRAWING_CHARACTERS = 4 * 1024 * 1024

export function drawMarkdown({ repository, source }: MarkdownDocument): MarkdownDrawing {
  const attachments = new Map<string, string>()
  const options: SafeMarkdownOptions = repository
    ? { ...repositoryMarkdownOptions(repository), components: buildMarkdownComponents('document', MarkdownAnchor) }
    : {
        components: requestMarkdownComponents(buildMarkdownComponents('compact', MarkdownAnchor), (id, label) => {
          if (!attachments.has(id)) attachments.set(id, label)
          return <Attachment id={id} label={label} />
        }),
      }
  const blocks = childrenOf(drawSafeMarkdown(source, { ...options, components: withoutSyntaxNodes(options.components) }))
  const html = renderToStaticMarkup(<>{blocks}</>)
  const parts = attachments.size === 0 ? [{ html }] : partsAroundAttachments(blocks)
  const characters = parts.reduce((sum, part) => sum + ('html' in part ? part.html : JSON.stringify(part.node)).length, 0)
  return characters > LARGEST_DRAWING_CHARACTERS
    ? { kind: 'failed' }
    : { attachments: [...attachments], kind: 'drawn', parts }
}

function Attachment(attachment: { id: string; label: string }) {
  return <span>{attachment.label}</span>
}

function withoutSyntaxNodes(components: SafeMarkdownOptions['components']) {
  return Object.fromEntries(Object.entries(components ?? {}).map(([tag, component]) => [
    tag,
    (props: object) => (component as (props: object) => ReactNode)({ ...props, node: undefined }),
  ])) as SafeMarkdownOptions['components']
}

function partsAroundAttachments(blocks: ReactNode[]) {
  const parts: DrawnPart[] = []
  let waiting: ReactNode[] = []
  const drawWaiting = () => {
    if (waiting.length > 0) parts.push({ html: renderToStaticMarkup(<>{waiting}</>) })
    waiting = []
  }
  for (const block of blocks) {
    const nodes = drawnNodes(block)
    if (nodes.some(holdsAttachment)) {
      drawWaiting()
      for (const node of nodes) parts.push({ node })
    } else {
      waiting.push(block)
    }
  }
  drawWaiting()
  return parts
}

function childrenOf({ props }: ReactElement) {
  const { children } = props as { children?: ReactNode | ReactNode[] }
  return Array.isArray(children) ? children : [children]
}

function drawnNodes(node: ReactNode): DrawnNode[] {
  if (Array.isArray(node)) return node.flatMap(drawnNodes)
  if (typeof node === 'string' || typeof node === 'number') return [String(node)]
  if (!isValidElement<Record<string, unknown>>(node)) return []
  const { props, type } = node
  if (type === Attachment) {
    const { id, label } = props as ComponentProps<typeof Attachment>
    return [{ attachment: id, label }]
  }
  if (typeof type === 'function') return drawnNodes((type as (props: object) => ReactNode)(props))
  const children = childrenOf(node).flatMap(drawnNodes)
  if (typeof type !== 'string') return children
  const properties = Object.entries(props).filter(([name, value]) => name !== 'children' && value !== undefined)
  return [{ children, props: Object.fromEntries(properties) as Record<string, string>, tag: type }]
}

function holdsAttachment(node: DrawnNode): boolean {
  return typeof node !== 'string' && ('attachment' in node || node.children.some(holdsAttachment))
}
