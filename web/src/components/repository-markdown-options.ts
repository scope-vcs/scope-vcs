import rehypeSlug from 'rehype-slug'
import { REPOSITORY_MARKDOWN_HEADING_PREFIX, resolveRepositoryMarkdownUrl, type RepositoryMarkdownContext } from './repository-markdown'
import type { SafeMarkdownOptions } from './safe-markdown'

export function repositoryMarkdownOptions(repository: RepositoryMarkdownContext) {
  return {
    rehypePlugins: [[rehypeSlug, { prefix: REPOSITORY_MARKDOWN_HEADING_PREFIX }]],
    urlTransform: (url) => resolveRepositoryMarkdownUrl(url, repository),
  } satisfies SafeMarkdownOptions
}
