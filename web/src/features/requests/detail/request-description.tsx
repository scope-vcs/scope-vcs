import { Button } from '@/components/ui/button'
import { Check, FilePenLine, FileText } from 'lucide-react'
import { useRef, useState, useId, useLayoutEffect } from 'react'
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
  const editing = editorMinHeight !== null
  const title = ask && !description && !editing ? 'Request' : 'Description'

  return (
    <section className="request-section pb-6">
      <h2 className="sr-only">{title}</h2>
      <div className="request-section-mark top-0" title={title}>
        {canEdit && !editing ? (
          <Button
            aria-label="Edit description"
            className="absolute text-success-strong pointer-coarse:size-11"
            onClick={() => {
              setError(null)
              setEditorMinHeight(renderedRef.current?.offsetHeight ?? 0)
            }}
            size="icon-sm"
            title="Edit description"
            type="button"
            variant="ghost"
          >
            <FilePenLine aria-hidden className="size-7 rounded-md bg-accent p-[5px]" />
          </Button>
        ) : <FileText aria-hidden className="size-[18px]" />}
      </div>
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
          placeholder="Explain the intent, approach, and how this request was tested."
          submitIcon={<Check className="size-3.5" />}
          submitLabel="Save"
          target="description"
        />
      ) : (
        <div className="max-w-[72ch] text-[15px] [&_:is(h1,h2,h3)]:text-[15px] [&_:is(h1,h2,h3)]:tracking-tight" ref={renderedRef}>
          {description ? (
            <RequestDiscussionMarkdown priorityAttachments={2} source={description} />
          ) : ask ? (
            <RequestDiscussionMarkdown priorityAttachments={2} source={ask.text} />
          ) : (
            <p className="text-sm leading-6 text-muted-foreground">
              No description yet.
            </p>
          )}
        </div>
      )}
      {ask && (description || editing) ? <RequestOriginalAsk asker={ask.asker} text={ask.text} /> : null}
    </section>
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
