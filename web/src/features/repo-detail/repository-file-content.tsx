import type { RepoParams } from '@/api/types'
import { PanelState } from '@/components/empty-state'
import { isRepositoryHtmlPath } from '@/components/repository-html'
import {
  RepositoryHtmlRenderer,
  type RepositoryHtmlMode,
} from '@/components/repository-html-renderer'
import {
  isRepositoryMarkdownPath,
  REPOSITORY_MARKDOWN_HEADING_PREFIX,
  resolveRepositoryMarkdownUrl,
  type RepositoryMarkdownContext,
} from '@/components/repository-markdown'
import { formatBytes } from '@/lib/format-bytes'
import { FileQuestion } from 'lucide-react'
import { CodeSourceView } from '../code-render/prerendered-code'
import type { RepoFile } from './repo-file-highlight'
import { repositoryVersionSearch, type RepositoryVersion } from './repository-version'
import { cn } from '@/lib/utils'
import rehypeSlug from 'rehype-slug'
import { markdownComponents } from '../../components/markdown-components'
import { SafeMarkdown } from '../../components/safe-markdown'

export function RepositoryFileContent({
  file,
  htmlMode,
  params,
  version,
}: {
  file: RepoFile
  htmlMode: RepositoryHtmlMode
  params: RepoParams
  version: RepositoryVersion
}) {
  if (file.content.kind !== 'text') {
    return (
      <PanelState>
        <FileQuestion className="size-5" />
        <span>
          Binary file not rendered ·{' '}
          {formatBytes(file.content.size_bytes)} ·{' '}
          {file.content.oid.slice(0, 12)}
        </span>
      </PanelState>
    )
  }

  if (isRepositoryMarkdownPath(file.path)) {
    return (
      <RepositoryMarkdownRenderer
        repository={{ ...params, markdownPath: file.path, version: repositoryVersionSearch(version) }}
        source={file.content.text}
      />
    )
  }

  if (isRepositoryHtmlPath(file.path)) {
    return (
      <RepositoryHtmlRenderer
        highlightedHtml={file.highlightedHtml}
        identity={`${file.path}\0${file.oid}`}
        key={`${file.path}:${file.oid}`}
        path={file.path}
        mode={htmlMode}
        source={file.content.text}
      />
    )
  }

  return (
    <CodeSourceView highlightedHtml={file.highlightedHtml} pending={!!file.pendingHighlight} source={file.content.text} />
  )
}

function RepositoryMarkdownRenderer({
  className,
  repository,
  source,
}: {
  className?: string
  repository: RepositoryMarkdownContext
  source: string
}) {
  return (
    <article
      className={cn(
        'mx-auto w-full max-w-[48rem] wrap-anywhere py-5 text-[15px] leading-7 text-foreground sm:px-8 sm:py-9',
        className,
      )}
    >
      <SafeMarkdown
        components={markdownComponents('document')}
        rehypePlugins={[[rehypeSlug, { prefix: REPOSITORY_MARKDOWN_HEADING_PREFIX }]]}
        urlTransform={(url) => resolveRepositoryMarkdownUrl(url, repository)}
      >
        {source}
      </SafeMarkdown>
    </article>
  )
}
