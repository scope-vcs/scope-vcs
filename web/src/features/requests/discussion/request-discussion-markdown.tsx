import { markdownComponents } from '@/components/markdown-link'
import { SafeMarkdown } from '@/components/safe-markdown'
import { cn } from '@/lib/utils'
import { useMemo } from 'react'
import { DrawnMarkdown, useMarkdownDrawing } from '../../markdown/drawn-markdown'
import { RequestAttachmentMedia } from '../attachments/request-attachment-media'
import { requestAttachmentIdsInMarkdown } from '../attachments/request-attachment-reference'
import { requestMarkdownComponents } from './request-markdown-components'

const defaultRequestMarkdown = createRequestMarkdown(new Set())

function createRequestMarkdown(priorityIds: ReadonlySet<string>) {
  const attachment = (id: string, label: string) => (
    <RequestAttachmentMedia attachmentId={id} label={label} priority={priorityIds.has(id)} />
  )
  return { attachment, components: requestMarkdownComponents(markdownComponents('compact'), attachment) }
}

export function RequestDiscussionMarkdown({
  className,
  priorityAttachments = 0,
  source,
}: {
  className?: string
  priorityAttachments?: number
  source: string
}) {
  const shown = useMarkdownDrawing({ source })
  const priorityIdsKey = priorityAttachments === 0 || shown === 'plain' ? '' : (
    shown === 'in place' ? requestAttachmentIdsInMarkdown(source) : shown.attachments.map(([id]) => id)
  ).slice(0, priorityAttachments).join('\n')
  const { attachment, components } = useMemo(
    () => priorityIdsKey
      ? createRequestMarkdown(new Set(priorityIdsKey.split('\n')))
      : defaultRequestMarkdown,
    [priorityIdsKey],
  )
  const classes = cn(
    'min-w-0 text-[15px] leading-6 [overflow-wrap:anywhere] [&>:first-child]:mt-0 [&>:last-child]:mb-0',
    className,
  )

  if (shown === 'plain') return <div className={cn(classes, 'whitespace-pre-wrap')}>{source}</div>
  if (shown !== 'in place') return <DrawnMarkdown attachment={attachment} className={classes} drawing={shown} />
  return (
    <SafeMarkdown className={classes} components={components}>
      {source}
    </SafeMarkdown>
  )
}
