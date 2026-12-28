import type { ComponentProps } from 'react'
import Markdown, { defaultUrlTransform, type UrlTransform } from 'react-markdown'
import remarkGfm from 'remark-gfm'
import { cn } from '../lib/utils'
import { limitAddresses, limitMarkdown } from './markdown-limits'

export type SafeMarkdownOptions = {
  components?: ComponentProps<typeof Markdown>['components']
  rehypePlugins?: ComponentProps<typeof Markdown>['rehypePlugins']
  urlTransform?: UrlTransform
}

export function SafeMarkdown({
  children,
  className,
  ...options
}: SafeMarkdownOptions & {
  children: string
  className?: string
}) {
  return (
    <div className={cn(className)}>
      <Markdown {...safeOptions(children, options)} />
    </div>
  )
}

export function drawSafeMarkdown(source: string, options: SafeMarkdownOptions) {
  return Markdown(safeOptions(source, options))
}

function safeOptions(source: string, { components, rehypePlugins, urlTransform = defaultUrlTransform }: SafeMarkdownOptions) {
  return {
    children: source,
    components,
    rehypePlugins,
    remarkPlugins: [limitMarkdown, remarkGfm],
    skipHtml: true,
    urlTransform: limitAddresses(source, urlTransform),
  }
}
