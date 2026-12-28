import { createElement, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { X } from 'lucide-react'
import { Button } from '@/components/ui/button'
import type { RepoParams } from '@/api/types'
import { readPreferenceCookie, savePreferenceCookie } from '@/lib/preference-cookie'
import type { RequestPresentation, RequestSummaryResponse } from '@/api/types.generated'
import { useMarkdownDrawing } from '../../markdown/drawn-markdown'
import { RequestAttachmentMedia } from '../attachments/request-attachment-media'
import { requestAttachmentLabels } from '../attachments/request-attachment-reference'
import { RestoreDiscussionScrollContext } from '../discussion/request-discussion-scroll-context'
import { PresentationNavigation } from './presentation-navigation'
import { RequestVisual, visualsEnabled } from './visual'
import { parseLayout, type ComponentName, type LayoutNode } from './layout'
import { SharedLayoutComponent } from '../../repo-detail/shared-layout-component'
import { isSharedLayoutComponent, type SharedLayoutComponentName } from '../../repo-detail/shared-layout-components'
import './presentation.css'

type Slots = Record<Exclude<ComponentName, 'feedback' | SharedLayoutComponentName>, ReactNode>

async function loadFiles(files: File[]) {
  const index = files.find(file => file.name === 'index.html')
  if (!index || files.length > 5 || files.reduce((n, file) => n + file.size, 0) > 288 * 1024) {
    throw new Error('Select index.html and up to four HTML visuals from the same folder.')
  }
  const visuals: Record<string, string> = {}
  for (const file of files) {
    if (file === index) continue
    const key = /^([a-z0-9_-]{1,48})\.html$/.exec(file.name)?.[1]
    if (!key || Object.hasOwn(visuals, key)) throw new Error('Invalid or duplicate visual filename.')
    Object.defineProperty(visuals, key, { value: await file.text(), enumerable: true })
  }
  const layout = { html: await index.text(), visuals }
  parseLayout(layout)
  return layout
}

const VIEW_COOKIE = 'scope-request-view'

export function PresentationView({ focusedDiscussionId, presentation, preview, slots, params, request, notices, showChecks, children }: {
  focusedDiscussionId?: string
  presentation: RequestPresentation | null
  preview: boolean
  slots: Slots
  params: RepoParams
  request: RequestSummaryResponse
  notices: ReactNode
  showChecks: boolean
  children: ReactNode
}) {
  const [preferredStandard, setStandard] = useState(() => !preview && readPreferenceCookie(VIEW_COOKIE) === 'standard')
  const [local, setLocal] = useState<RequestPresentation | null>(null)
  const [error, setError] = useState('')
  const [expanded, setExpanded] = useState<{ compose: boolean } | false>()
  const [focus, setFocus] = useState(focusedDiscussionId)
  if (focus !== focusedDiscussionId) {
    setFocus(focusedDiscussionId)
    setExpanded(undefined)
  }
  const panel = useRef<HTMLElement>(null)
  const opener = useRef<HTMLElement | null>(null)
  const layout = preview ? local : presentation
  const parsed = useMemo(() => {
    if (!layout || (!visualsEnabled && Object.keys(layout.visuals).length > 0)) return null
    try { return parseLayout(layout) } catch { return null }
  }, [layout])
  const description = useMarkdownDrawing({ source: request.description_markdown })
  const labels = useMemo(
    () => description === 'plain' ? null
      : description === 'in place' ? requestAttachmentLabels(request.description_markdown) : new Map(description.attachments),
    [description, request.description_markdown],
  )
  const standard = preferredStandard || !parsed
  const inlineDiscussion = parsed?.has('discussion') ?? false
  const open = expanded === undefined ? inlineDiscussion || Boolean(focusedDiscussionId) : Boolean(expanded)
  const canAsk = request.permissions.can_open_discussion && request.state !== 'Closed' && request.state !== 'Merged'

  function toggleView() {
    setExpanded(undefined)
    setStandard(!standard)
    if (!preview) savePreferenceCookie(VIEW_COOKIE, standard ? 'author' : 'standard')
  }

  function revealDiscussion(compose: boolean) {
    if (document.activeElement instanceof HTMLElement) opener.current = document.activeElement
    setExpanded({ compose })
  }

  useEffect(() => {
    const target = panel.current
    if (!target || !expanded || standard) return
    target.focus({ preventScroll: true })
    if (!expanded.compose) {
      target.scrollIntoView({ block: 'start' })
      return
    }
    const focusEditor = () => {
      const editor = target.querySelector<HTMLTextAreaElement>('textarea[data-discussion-composer]')
      if (!editor || document.activeElement !== target) return
      editor.focus({ preventScroll: true })
      editor.scrollIntoView({ block: 'center' })
    }
    const observer = new MutationObserver(focusEditor)
    observer.observe(target, { childList: true, subtree: true })
    const disconnect = () => observer.disconnect()
    target.addEventListener('blur', disconnect, { once: true })
    focusEditor()
    return () => {
      disconnect()
      target.removeEventListener('blur', disconnect)
    }
  }, [expanded, standard])

  const discussion = open && (
    <section className="presentation-discussion" key="discussion" ref={panel} tabIndex={-1}>
      <div className="flex items-center justify-between">
        <h2 className="text-lg font-semibold tracking-tight">Discussion</h2>
        <Button aria-label="Close discussion" size="icon-sm" variant="ghost" onClick={() => {
          setExpanded(false)
          opener.current?.focus()
        }}>
          <X />
        </Button>
      </div>
      <RestoreDiscussionScrollContext value={!expanded}>{slots.discussion}</RestoreDiscussionScrollContext>
    </section>
  )

  function render(node: LayoutNode, key: number): ReactNode {
    if (typeof node === 'string') return node
    if ('tag' in node) return createElement(node.tag, { key, className: 'presentation-element', style: node.style }, ...node.children.map(render))
    if ('visual' in node) {
      const source = layout?.visuals[node.visual] ?? ''
      return <RequestVisual key={node.visual + source} name={node.visual} source={source} />
    }
    if ('media' in node) {
      const label = labels ? labels.get(node.media) : ''
      return label === undefined
        ? <p key={node.media} className="text-sm text-muted-foreground">This media isn’t in the request description.</p>
        : <RequestAttachmentMedia key={node.media} attachmentId={node.media} expanded label={label} priority />
    }
    const name = node.component
    if (isSharedLayoutComponent(name)) return <SharedLayoutComponent key={key} name={name} />
    if (name === 'feedback') {
      if (!canAsk) return null
      return <Button key={key} className="text-muted-foreground" size="sm" variant="ghost" onClick={() => revealDiscussion(true)}>
        Ask for changes
      </Button>
    }
    if (name === 'discussion') return discussion
    if (preview && name === 'merge') return <Button key={key} size="sm" disabled>Merge</Button>
    return slots[name] ? <div key={key} data-control={name}>{slots[name]}</div> : null
  }

  return (
    <>
      <div className={standard ? 'px-(--app-inset) pt-3 pb-4' : 'presentation-layout'}>
        <PresentationNavigation
          author={preview ? null : slots.author}
          params={params}
          request={request}
          standard={standard}
          toggleView={parsed ? toggleView : undefined}
          discussionOpen={open}
          onDiscussion={() => open ? setExpanded(false) : revealDiscussion(false)}
        />
        {preview && <label className="my-3 block cursor-pointer text-sm font-medium">
          Local preview
          <input type="file" multiple accept=".html" className="block w-full text-xs file:mr-2 file:underline" onChange={event => {
            const files = Array.from(event.target.files ?? [])
            if (!files.length) return
            event.target.value = ''
            void loadFiles(files).then(next => {
              setLocal(next)
              setError('')
              setStandard(false)
              setExpanded(undefined)
            }, reason => setError(reason instanceof Error ? reason.message : 'Unable to read layout.'))
          }}/>
        </label>}
        {preview && <p className="pb-2 text-sm text-muted-foreground" role="status">
          {error || (local && !parsed ? 'Visuals are disabled on this server.' : 'Select index.html and its visuals together. Files stay on this device.')}
        </p>}
        {!standard && layout && (
          <div className="presentation">
            {parsed.nodes.map(render)}
            <div className="presentation-notices">
              {!parsed.has('status') && slots.status}
              {showChecks && !parsed.has('checks') && slots.checks}
              {notices}
              {!preview && !parsed.has('merge') && slots.merge}
            </div>
            {!inlineDiscussion && discussion}
          </div>
        )}
      </div>
      {standard && children}
    </>
  )
}
