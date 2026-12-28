import type { RepoParams } from '@/api/types'
import type { RequestSummaryResponse, ViewId } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { useRepoViews } from '@/features/repo-detail/repo-layout-context'
import { invalidateRepoResources } from '@/features/repo-detail/repo-resource'
import { resourceErrorMessage } from '@/lib/use-cached-resource'
import { createRequest } from '@/routes/-request-workspace-actions'
import { Link, useNavigate } from '@tanstack/react-router'
import { Combine, Plus, Reply } from 'lucide-react'
import { useState, type SubmitEvent } from 'react'

export function RequestCreateDialog({ params, view, scope, ask, kind, compact = false, alternativeTo, disabled = false, hideTrigger = false, sources }: {
  compact?: boolean
  disabled?: boolean
  hideTrigger?: boolean
  params: RepoParams
  view: ViewId
  scope: string
  ask?: RequestSummaryResponse
  kind: 'ask' | 'draft'
  alternativeTo?: string
  sources?: { id: string; title: string; revision_id: string }[]
}) {
  const views = useRepoViews()
  const navigate = useNavigate()
  const [open, setOpen] = useState(false)
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [created, setCreated] = useState<string | null>(null)
  const [selected, setSelected] = useState<string[]>([])
  const draft = kind === 'draft'
  const label = sources ? 'Combine approaches' : alternativeTo ? 'Try another approach' : ask ? 'Respond' : draft ? 'New draft' : 'New ask'
  const pins = sources?.filter(source => selected.includes(source.revision_id))
  const stale = pins !== undefined && pins.length !== selected.length
  const incomplete = pins !== undefined && (stale || pins.length < 2)

  async function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault()
    if (pending || disabled || created || incomplete) return
    const fields = new FormData(event.currentTarget)
    function field(name: string) {
      const value = fields.get(name)
      return typeof value === 'string' ? value : ''
    }
    const base = { ...params, view, title: field('title') }
    setError(null)
    setPending(true)
    try {
      const { request } = await createRequest({
        data: draft
          ? {
              ...base, kind: 'draft', name: field('name'), resolves: ask?.id, body: field('body'),
              alternative_to: alternativeTo,
              derived_from: pins?.map(({ id, revision_id }) => ({ request_id: id, revision_id })),
            }
          : { ...base, kind: 'ask', body: field('body') },
      })
      setCreated(request.id)
      invalidateRepoResources(scope, alternativeTo
        ? [{ topic: 'requestList' }, { topic: 'request', requestId: alternativeTo }]
        : [{ topic: 'requestList' }])
      await navigate({
        to: '/$owner/$repo/requests/$requestId',
        params: { ...params, requestId: request.id },
        search: (current) => ({ view: current.view }),
      })
      setOpen(false)
    } catch (cause) {
      setError(resourceErrorMessage(cause, 'Could not create the request.'))
    } finally {
      setPending(false)
    }
  }

  return (
    <Dialog open={open} onOpenChange={(value) => {
      if (pending) return
      setOpen(value)
      if (value) {
        setError(null)
        setCreated(null)
        setSelected(sources?.filter(source => sources.length === 2 || source.id === alternativeTo).map(source => source.revision_id) ?? [])
      }
    }}>
      {!disabled && !hideTrigger && (!sources || sources.length >= 2) && <DialogTrigger asChild>
        {compact ? (
          <Button aria-label={label} size="icon-sm" title={label} variant="secondary">
            <Plus aria-hidden="true" />
          </Button>
        ) : (
          <Button size="sm" variant={alternativeTo ? 'ghost' : 'default'}>{sources ? <Combine /> : ask ? <Reply /> : <Plus />}{label}</Button>
        )}
      </DialogTrigger>}
      <DialogContent className="grid-cols-1 max-w-md">
        <DialogHeader>
          <DialogTitle className="[overflow-wrap:anywhere]">{ask ? `Respond to ${ask.handle}` : label}</DialogTitle>
          <DialogDescription className="[overflow-wrap:anywhere]">
            {params.owner}/{params.repo} · {views.name(view)} view
            {alternativeTo && (view === views.anyone ? ' · Draft visible to you and invitees' : ' · Draft visible to maintainers of this view')}
          </DialogDescription>
        </DialogHeader>
        {created ? (
          <Link className="underline" params={{ ...params, requestId: created }} to="/$owner/$repo/requests/$requestId">
            Open the created request
          </Link>
        ) : (
          <form className="grid min-w-0 gap-4" onSubmit={(event) => void submit(event)}>
            {disabled && <p className="text-warning-strong" role="alert">This request is no longer available for a new approach. Copy your notes before closing.</p>}
            {!disabled && sources && (
              <fieldset className="grid min-w-0 gap-1">
                <legend className="mb-1">Choose at least two approaches</legend>
                {sources.map(({ id, title, revision_id }) => (
                  <label className="flex min-h-8 items-center gap-2 [overflow-wrap:anywhere]" key={id}>
                    <input
                      checked={selected.includes(revision_id)}
                      className="shrink-0 accent-success"
                      onChange={event => {
                        const current = pins?.map(pin => pin.revision_id) ?? []
                        setSelected(event.target.checked ? [...current, revision_id] : current.filter(pin => pin !== revision_id))
                      }}
                      type="checkbox"
                    />
                    <span>{title} <span className="font-mono text-xs text-muted-foreground">{revision_id.slice(-7)}</span></span>
                  </label>
                ))}
                {sources.length < 2 ? (
                  <p className="text-warning-strong" role="alert">Only one approach is still open. You can copy your notes before closing.</p>
                ) : stale && (
                  <div className="text-warning-strong" role="alert">
                    A source changed or closed. Review the remaining revisions.
                    <Button type="button" size="sm" variant="ghost" onClick={() => setSelected(pins.map(pin => pin.revision_id))}>
                      Keep checked revisions
                    </Button>
                  </div>
                )}
              </fieldset>
            )}
            <label className="grid min-w-0 gap-1.5">
              Title
              <Input defaultValue={ask?.title} name="title" required />
            </label>
            {draft && (
              <label className="grid min-w-0 gap-1.5">
                Branch name
                <Input defaultValue={ask?.ask?.suggested_branch_name} maxLength={48} name="name" placeholder="improve-checkout" required />
                <span className="text-xs text-muted-foreground">Use lowercase letters, digits and hyphens.</span>
              </label>
            )}
            {(!draft || alternativeTo) && (
              <label className="grid min-w-0 gap-1.5">
                {sources ? 'What should the new approach keep?' : alternativeTo ? 'What would you try?' : 'What would you like changed?'}
                <textarea className="rounded-md border border-input bg-secondary p-3" name="body" required={!draft} rows={draft ? 3 : 5} />
              </label>
            )}
            <p className="text-xs leading-5 text-muted-foreground">
              {sources
                ? 'The draft links to these revisions. Push the combined changes yourself before submitting for review.'
                : alternativeTo
                  ? 'Start from the same base. The original stays open while you work on the draft.'
                  : draft
                    ? 'Start a draft from main. Add a description and push your changes before submitting for review.'
                    : view === views.anyone ? 'Anyone can read this ask.' : 'Readers of this view can see your ask.'}
            </p>
            <Button className="justify-self-end" disabled={pending || disabled || incomplete} type="submit">
              {pending ? 'Creating…' : draft ? 'Create draft' : 'Publish ask'}
            </Button>
          </form>
        )}
        {error && <p className="text-sm text-danger-strong" role="alert">{error}</p>}
      </DialogContent>
    </Dialog>
  )
}
