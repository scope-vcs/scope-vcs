import { useHydrated } from '@/lib/use-hydrated'
import { useThemeType } from '@/lib/use-theme-type'
import { displayRouteFilePath } from '@/lib/route-file'
import { useMemo } from 'react'
import { CodeSourceView } from '@/features/code-render/prerendered-code'
import { repositoryHtmlDocument } from './repository-html'
import { PersistentRepositoryHtmlPreview } from './repository-html-preview-store'

export type RepositoryHtmlMode = 'preview' | 'source'

export function RepositoryHtmlRenderer({
  highlightedHtml,
  identity,
  path,
  mode,
  source,
}: {
  highlightedHtml: string | null
  identity: string
  path: string
  mode: RepositoryHtmlMode
  source: string
}) {
  const theme = useThemeType()
  const hydrated = useHydrated()
  const document = useMemo(
    () => repositoryHtmlDocument(source, theme),
    [source, theme],
  )
  const previewIdentity = `${identity}:${theme}`

  if (mode === 'source') {
    return <CodeSourceView highlightedHtml={highlightedHtml} source={source} />
  }
  return (
    <div className="h-[var(--preview-height,100cqh)] [container-type:inline-size] [&>div]:h-full">
      {hydrated && (
        <PersistentRepositoryHtmlPreview
          className="block size-full border-0 bg-background [zoom:min(1,calc(100cqw/320px))]"
          identity={previewIdentity}
          key={previewIdentity}
          srcDoc={document}
          title={`${displayRouteFilePath(path)} preview`}
        />
      )}
    </div>
  )
}
