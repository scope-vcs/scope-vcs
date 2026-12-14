import { markdownComponents } from '@/components/markdown-components'
import { SafeMarkdown } from '@/components/safe-markdown'
import { cn } from '@/lib/utils'
import { type ComponentProps, type ReactNode, useMemo } from 'react'
import { RequestAttachmentMedia } from '../attachments/request-attachment-media'
import {
  requestAttachmentIdFromUrl,
  requestAttachmentIdsInMarkdown,
} from '../attachments/request-attachment-reference'

const compactMarkdownComponents = markdownComponents('compact')

function createRequestMarkdownComponents(priorityIds: ReadonlySet<string>) {
  return {
    ...compactMarkdownComponents,
    a: ({ children, href, ...props }: ComponentProps<'a'>) => {
      const attachmentId = requestAttachmentIdFromUrl(href)
      return attachmentId
        ? (
          <RequestAttachmentMedia
            attachmentId={attachmentId}
            label={textOf(children)}
            priority={priorityIds.has(attachmentId)}
          />
        )
        : compactMarkdownComponents.a({ children, href, ...props })
    },
    img: ({ alt, src }: ComponentProps<'img'>) => {
      const attachmentId = requestAttachmentIdFromUrl(src)
      return attachmentId ? (
        <RequestAttachmentMedia
          attachmentId={attachmentId}
          label={alt ?? ''}
          priority={priorityIds.has(attachmentId)}
        />
      ) : (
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

const defaultRequestMarkdownComponents = createRequestMarkdownComponents(new Set())

export function RequestDiscussionMarkdown({
  className,
  priorityAttachments = 0,
  source,
}: {
  className?: string
  priorityAttachments?: number
  source: string
}) {
  const priorityIdsKey = priorityAttachments > 0
    ? requestAttachmentIdsInMarkdown(source).slice(0, priorityAttachments).join('\n')
    : ''
  const components = useMemo(
    () => priorityIdsKey
      ? createRequestMarkdownComponents(new Set(priorityIdsKey.split('\n')))
      : defaultRequestMarkdownComponents,
    [priorityIdsKey],
  )

  return (
    <SafeMarkdown
      className={cn(
        'min-w-0 text-[15px] leading-6 [overflow-wrap:anywhere] [&>:first-child]:mt-0 [&>:last-child]:mb-0',
        className,
      )}
      components={components}
    >
      {source}
    </SafeMarkdown>
  )
}

function textOf(node: ReactNode): string {
  if (typeof node === 'string' || typeof node === 'number') return String(node)
  if (Array.isArray(node)) return node.map(textOf).join('')
  return ''
}
