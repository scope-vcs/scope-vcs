import { useRouter } from '@tanstack/react-router'
import type { MouseEvent } from 'react'
import { buildMarkdownComponents, MarkdownAnchor, type MarkdownLinkProps, type MarkdownScale } from './markdown-components'
import { markdownClientNavigationHref } from './markdown-link-navigation'

const MARKDOWN_COMPONENTS = {
  compact: buildMarkdownComponents('compact', MarkdownLink),
  document: buildMarkdownComponents('document', MarkdownLink),
}

export function markdownComponents(scale: MarkdownScale) {
  return MARKDOWN_COMPONENTS[scale]
}

function MarkdownLink({ onClick, ...props }: MarkdownLinkProps) {
  const router = useRouter()

  return (
    <MarkdownAnchor
      {...props}
      onClick={(event: MouseEvent<HTMLAnchorElement>) => {
        onClick?.(event)
        followMarkdownLink(event, { download: props.download, href: props.href ?? '', target: props.target }, router)
      }}
    />
  )
}

export function followMarkdownLink(
  event: MouseEvent,
  link: { download?: boolean | string; href: string; target?: string },
  router: ReturnType<typeof useRouter>,
) {
  const { altKey, button, ctrlKey, defaultPrevented, metaKey, shiftKey } = event
  const destination = markdownClientNavigationHref(
    { altKey, button, ctrlKey, defaultPrevented, metaKey, shiftKey, ...link },
    window.location.href,
    (pathname) => {
      const [, , foundRoute] = router.getMatchedRoutes(pathname)
      return foundRoute !== undefined
    },
  )
  if (!destination) return

  event.preventDefault()
  void router.navigate({ href: destination })
}
