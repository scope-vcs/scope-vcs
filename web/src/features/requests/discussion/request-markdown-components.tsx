import type { ComponentProps, ReactNode } from 'react'
import type { buildMarkdownComponents } from '../../../components/markdown-components'
import { cn } from '../../../lib/utils'
import { requestAttachmentIdFromUrl } from '../attachments/request-attachment-reference'

export function requestMarkdownComponents(
  compactMarkdownComponents: ReturnType<typeof buildMarkdownComponents>,
  attachment: (id: string, label: string) => ReactNode,
) {
  return {
    ...compactMarkdownComponents,
    a: ({ children, href, ...props }: ComponentProps<'a'>) => {
      const attachmentId = requestAttachmentIdFromUrl(href)
      return attachmentId
        ? attachment(attachmentId, textOf(children))
        : compactMarkdownComponents.a({ children, href, ...props })
    },
    img: ({ alt, src }: ComponentProps<'img'>) => {
      const attachmentId = requestAttachmentIdFromUrl(src)
      return attachmentId ? attachment(attachmentId, alt ?? '') : (
        <span className="my-3 block border-l-2 border-border pl-3 text-sm italic text-muted-foreground">
          Image omitted{alt ? `: ${alt}` : ''}
        </span>
      )
    },
    p: ({ className, ...props }: ComponentProps<'p'>) => (
      <div className={cn('my-2 text-pretty has-[>.request-attachment:only-child]:inline', className)} {...props} />
    ),
  }
}

function textOf(node: ReactNode): string {
  if (typeof node === 'string' || typeof node === 'number') return String(node)
  if (Array.isArray(node)) return node.map(textOf).join('')
  return ''
}
