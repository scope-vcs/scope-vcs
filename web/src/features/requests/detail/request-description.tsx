import { Button } from '@/components/ui/button'
import { compactDiscussionSummary } from '../discussion/discussion-preview-text'
import { Check, Image, Pencil, Video } from 'lucide-react'
import { useMemo, useRef, useState, useId, useLayoutEffect } from 'react'
import { requestAttachmentReferences } from '../attachments/request-attachment-reference'
import { useRequestAttachments } from '../attachments/request-attachment-context'
import { RequestAttachmentMedia } from '../attachments/request-attachment-media'
import { RequestAttachmentEditor } from '../attachments/request-attachment-editor'
import { RequestDiscussionMarkdown } from '../discussion/request-discussion-markdown'
import { cn } from '@/lib/utils'

export function RequestDescription({
  ask,
  canEdit,
  description,
  onSave,
}: {
  ask: { asker: string | null; text: string } | null
  canEdit: boolean
  description: string
  onSave: (description: string, expectedDescription: string) => Promise<boolean>
}) {
  const [editorMinHeight, setEditorMinHeight] = useState<number | null>(null)
  const [error, setError] = useState<string | null>(null)
  const renderedRef = useRef<HTMLDivElement>(null)
  const [full, setFull] = useState(false)
  const body = description || (ask?.text ?? '')
  const long = body.length > 420 || body.split('\n').length > 10 || (body.length > 175 && body.includes('/request-attachments/'))
  const media = useMemo(() => long && body.includes('/request-attachments/') ? requestAttachmentReferences(body) : [], [body, long])
  const preview = compactDiscussionSummary(body)
  const mediaOnly = media.length > 0 && (preview === 'Untitled discussion' || media.some((entry) => entry.label === preview))
  const editing = editorMinHeight !== null

  return (
    <section className="relative min-w-0 pb-1">
      {canEdit && !editing ? (
        <Button
          aria-label="Edit description"
          className="absolute -top-1 right-0 text-muted-foreground"
          onClick={() => {
            setError(null)
            setEditorMinHeight(renderedRef.current?.offsetHeight ?? 0)
          }}
          size="icon-sm"
          title="Edit description"
          type="button"
          variant="ghost"
        >
          <Pencil />
        </Button>
      ) : null}

      {editing ? (
        <RequestAttachmentEditor
          autoFocus
          enterSubmits={false}
          error={error}
          initialText={description}
          label="Request description"
          minHeight={editorMinHeight}
          onCancel={() => setEditorMinHeight(null)}
          onSubmit={async (markdown, baseText) => {
            setError(null)
            try {
              if (await onSave(markdown, baseText ?? description)) {
                setEditorMinHeight(null)
                return true
              }
              setError('The request description could not be saved.')
            } catch (saveError) {
              setError(saveError instanceof Error ? saveError.message : 'The request description could not be saved.')
            }
            return false
          }}
          placeholder="What changed?"
          submitIcon={<Check className="size-3.5" />}
          submitLabel="Save"
          target="description"
        />
      ) : (
        <div className={cn('max-w-[52rem]', canEdit && 'pr-9')} ref={renderedRef}>
          {long && !full ? (
            !mediaOnly && <p className="text-[14.5px] leading-relaxed text-foreground [overflow-wrap:anywhere]">
              {preview.length > 175 ? preview.slice(0, 175).trimEnd() + '…' : preview}
            </p>
          ) : body ? (
            <RequestDiscussionMarkdown priorityAttachments={2} source={body} />
          ) : (
            <p className="text-sm leading-6 text-muted-foreground">
              No description yet.
            </p>
          )}
        </div>
      )}
      {!editing && long && (
        <button aria-expanded={full} className="mt-1 inline-flex items-center gap-1 rounded py-1 text-[13px] font-medium hover:underline" onClick={() => setFull(!full)} type="button">
          {full ? 'Show less' : 'Read more'}
        </button>
      )}
      {!editing && !full && media.length > 0 && <DescriptionMedia media={media} />}
      {ask && (description || editing) ? <RequestOriginalAsk asker={ask.asker} text={ask.text} /> : null}
    </section>
  )
}

function DescriptionMedia({ media }: { media: ReturnType<typeof requestAttachmentReferences> }) {
  const { attachments } = useRequestAttachments()
  const [selected, select] = useState<string>()
  const current = media.find(({ id }) => id === selected) ?? media[0]
  if (!current) return null
  return (
    <div className="mt-3 min-w-0 [--request-media-height:18rem]">
      {media.length > 1 && (
        <div className="flex flex-wrap items-center gap-1" role="group" aria-label="Attachments">
          {media.map(({ id, label }, index) => {
            const file = attachments.get(id)
            const Icon = file?.kind === 'Video' ? Video : Image
            return (
              <button
                aria-pressed={id === current.id}
                className="inline-flex min-w-0 items-center gap-1.5 rounded-md px-2 py-1.5 text-[13px] text-muted-foreground hover:text-foreground aria-pressed:bg-secondary aria-pressed:text-foreground"
                key={id}
                onClick={() => select(id)}
                type="button"
              >
                <Icon aria-hidden className="size-4 shrink-0" />
                <span className="truncate">{label || (file?.filename ?? `Attachment ${index + 1}`)}</span>
              </button>
            )
          })}
        </div>
      )}
      <RequestAttachmentMedia attachmentId={current.id} label={current.label} priority />
    </div>
  )
}

const FOLDED_MAX_HEIGHT_PX = 168

function RequestOriginalAsk({ asker, text }: { asker: string | null; text: string }) {
  const body = useRef<HTMLDivElement>(null)
  const bodyId = useId()
  const [overflows, setOverflows] = useState(false)
  const [open, setOpen] = useState(false)

  useLayoutEffect(() => {
    const element = body.current
    if (!element) return
    const measure = () => setOverflows(element.scrollHeight > FOLDED_MAX_HEIGHT_PX)
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(element)
    return () => observer.disconnect()
  }, [text])

  const folded = overflows && !open

  return (
    <section className="mt-6 border-l-2 border-border-strong pl-4">
      <h2 className="text-sm leading-6">
        <span className="font-semibold">Original request</span>
        {asker ? <span className="text-muted-foreground"> by {asker}</span> : null}
      </h2>
      <div
        className={cn('relative overflow-hidden', folded && 'request-original-ask-folded')}
        id={bodyId}
        ref={body}
        style={folded ? { maxHeight: FOLDED_MAX_HEIGHT_PX } : undefined}
      >
        <RequestDiscussionMarkdown source={text} />
      </div>
      {overflows ? (
        <button
          aria-controls={bodyId}
          aria-expanded={open}
          className="mt-1 rounded-sm text-xs text-muted-foreground hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
          onClick={() => setOpen((current) => !current)}
          type="button"
        >
          {open ? 'Show less' : 'Show all'}
        </button>
      ) : null}
    </section>
  )
}
