import { createElement, useMemo, useState, type ReactNode } from 'react'
import { FileText, MessageSquare, PanelsTopLeft } from 'lucide-react'
import { Button } from '@/components/ui/button'
import type { RequestPresentation } from '@/api/types.generated'
import { demosEnabled, RequestDemo } from './demo'
import { parseLayout, type ComponentName, type LayoutNode } from './layout'
import './presentation.css'

type Slots = Record<Exclude<ComponentName, 'feedback'>, ReactNode>

async function loadFiles(files: File[]) {
  const index = files.find(file => file.name === 'index.html')
  if (!index || files.length > 5 || files.reduce((n, file) => n + file.size, 0) > 288 * 1024) {
    throw new Error('Select index.html and up to four HTML demos from the same folder.')
  }
  const demos: Record<string, string> = {}
  for (const file of files) {
    if (file === index) continue
    const key = /^([a-z0-9_-]{1,48})\.html$/.exec(file.name)?.[1]
    if (!key || Object.hasOwn(demos, key)) throw new Error('Invalid or duplicate demo filename.')
    Object.defineProperty(demos, key, { value: await file.text(), enumerable: true })
  }
  const layout = { html: await index.text(), demos }
  parseLayout(layout)
  return layout
}

export function PresentationView({ presentation, preview, slots, back, children }: {
  presentation: RequestPresentation | null
  preview: boolean
  slots: Slots
  back: ReactNode
  children: ReactNode
}) {
  const [standard, setStandard] = useState(false)
  const [local, setLocal] = useState<RequestPresentation | null>(null)
  const [error, setError] = useState('')
  const [feedback, setFeedback] = useState(false)
  const layout = preview ? local : presentation
  const nodes = useMemo(() => {
    if (!layout || (!demosEnabled && Object.keys(layout.demos).length > 0)) return null
    try { return parseLayout(layout) } catch { return null }
  }, [layout])

  function render(node: LayoutNode, key: number): ReactNode {
    if (typeof node === 'string') return node
    if ('tag' in node) return createElement(node.tag, { key, className: 'presentation-element' }, ...node.children.map(render))
    if ('demo' in node) return <RequestDemo key={node.demo} name={node.demo} source={layout?.demos[node.demo] ?? ''} />
    const name = node.component
    if (name === 'feedback') {
      return <Button key={key} variant="ghost" size="sm" onClick={() => {
        setFeedback(true)
        requestAnimationFrame(() => document.getElementById('presentation-discussion')?.focus())
      }}><MessageSquare/>Discussion</Button>
    }
    if (name === 'discussion') return discussion
    if (preview && name === 'merge') return <Button key={key} size="sm" disabled>Merge</Button>
    return slots[name] ? <div key={key} data-control={name}>{slots[name]}</div> : null
  }

  if (!preview && !nodes) return children
  const discussion = <div key="discussion" id="presentation-discussion" tabIndex={-1}>{slots.discussion}</div>
  return (
    <>
      <div className="flex flex-wrap items-center gap-2 px-(--app-inset) pt-3 text-muted-foreground">
        <div className="min-[701px]:hidden max-[440px]:[&_span]:sr-only">{back}</div>
        {!preview && !standard && <span className="text-xs">Author presentation</span>}
        {preview && <label className="cursor-pointer text-sm font-medium">
          Local preview
          <input type="file" multiple accept=".html" className="block max-w-52 text-xs file:mr-2 file:underline" onChange={event => {
            const files = Array.from(event.target.files ?? [])
            if (!files.length) return
            event.target.value = ''
            void loadFiles(files).then(next => {
              setLocal(next)
              setError('')
              setStandard(false)
            }, reason => setError(reason instanceof Error ? reason.message : 'Unable to read layout.'))
          }}/>
        </label>}
        {nodes && <Button className="ml-auto" variant="ghost" size="sm" onClick={() => setStandard(!standard)}>
          {standard ? <><PanelsTopLeft/>Presentation</> : <><FileText/>Standard view</>}
        </Button>}
      </div>
      {preview && <p className="px-(--app-inset) py-2 text-sm text-muted-foreground" role="status">
        {error || (local && !nodes ? 'Interactive previews are disabled on this server.' : 'Select index.html and its demos together. Files stay on this device.')}
      </p>}
      {standard || !nodes ? children : (
        <div className="presentation">
          {nodes.map(render)}
          {feedback && !layout?.html.includes('<scope-discussion') && discussion}
        </div>
      )}
    </>
  )
}
