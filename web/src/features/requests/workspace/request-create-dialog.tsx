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
import { Plus, Reply } from 'lucide-react'
import { useState, type SubmitEvent } from 'react'

export function RequestCreateDialog({ params, view, scope, ask, kind, compact = false }: {
  compact?: boolean
  params: RepoParams
  view: ViewId
  scope: string
  ask?: RequestSummaryResponse
  kind: 'ask' | 'draft'
}) {
  const views = useRepoViews()
  const navigate = useNavigate()
  const [open, setOpen] = useState(false)
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [created, setCreated] = useState<string | null>(null)
  const draft = kind === 'draft'
  const label = ask ? 'Respond' : draft ? 'New draft' : 'New ask'

  async function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault()
    if (pending || created) return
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
          ? { ...base, kind: 'draft', name: field('name'), resolves: ask?.id }
          : { ...base, kind: 'ask', body: field('body') },
      })
      setCreated(request.id)
      invalidateRepoResources(scope, [{ topic: 'requestList' }])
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
      }
    }}>
      <DialogTrigger asChild>
        {compact ? (
          <Button aria-label={label} size="icon-sm" title={label} variant="secondary">
            <Plus aria-hidden="true" />
          </Button>
        ) : (
          <Button size="sm">{ask ? <Reply /> : <Plus />}{label}</Button>
        )}
      </DialogTrigger>
      <DialogContent className="grid-cols-1 max-w-md">
        <DialogHeader>
          <DialogTitle className="[overflow-wrap:anywhere]">{ask ? `Respond to ${ask.handle}` : label}</DialogTitle>
          <DialogDescription className="[overflow-wrap:anywhere]">
            {params.owner}/{params.repo} · {views.name(view)} view
          </DialogDescription>
        </DialogHeader>
        {created ? (
          <Link className="underline" params={{ ...params, requestId: created }} to="/$owner/$repo/requests/$requestId">
            Open the created request
          </Link>
        ) : (
          <form className="grid min-w-0 gap-4" onSubmit={(event) => void submit(event)}>
            <label className="grid min-w-0 gap-1.5">
              Title
              <Input defaultValue={ask?.title} name="title" required />
            </label>
            {draft ? (
              <label className="grid min-w-0 gap-1.5">
                Branch name
                <Input defaultValue={ask?.ask?.suggested_branch_name} maxLength={48} name="name" placeholder="improve-checkout" required />
                <span className="text-xs text-muted-foreground">Use lowercase letters, digits and hyphens.</span>
              </label>
            ) : (
              <label className="grid min-w-0 gap-1.5">
                What would you like changed?
                <textarea className="rounded-md border border-input bg-secondary p-3" name="body" required rows={5} />
              </label>
            )}
            <p className="text-xs leading-5 text-muted-foreground">
              {draft
                ? 'Start a draft from main. Add a description and push your changes before submitting for review.'
                : view === views.anyone ? 'Anyone can read this ask.' : 'Readers of this view can see your ask.'}
            </p>
            <Button className="justify-self-end" disabled={pending} type="submit">
              {pending ? 'Creating…' : draft ? 'Create draft' : 'Publish ask'}
            </Button>
          </form>
        )}
        {error && <p className="text-sm text-danger-strong" role="alert">{error}</p>}
      </DialogContent>
    </Dialog>
  )
}
