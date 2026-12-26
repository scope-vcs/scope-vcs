import type { RepoParams } from '@/api/types'
import type { ViewId } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { useRepoViews } from '@/features/repo-detail/repo-layout-context'
import { invalidateRepoResources } from '@/features/repo-detail/repo-resource'
import { resourceErrorMessage } from '@/lib/use-cached-resource'
import { createRequest } from '@/routes/-request-workspace-actions'
import { Link } from '@tanstack/react-router'
import { CornerDownLeft, Plus } from 'lucide-react'
import { useCallback, useState, type SubmitEvent } from 'react'

export function useIdeaCapture(params: RepoParams, view: ViewId, scope: string | null) {
  const views = useRepoViews()
  const [title, setTitle] = useState('')
  const keepTypedBeforeScripts = useCallback((input: HTMLInputElement | null) => {
    if (input?.value) setTitle(input.value)
  }, [])
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [saved, setSaved] = useState<{ id: string; view: ViewId } | null>(null)
  const idea = title.trim()
  const visibility = view === views.anyone ? 'Anyone can read this idea.' : `Visible to readers of the ${views.name(view)} view.`
  async function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault()
    if (!scope || !idea || pending) return
    setPending(true)
    setError(null)
    try {
      const { request } = await createRequest({ data: {
        ...params, view, kind: 'ask', title: idea, body: idea.replace(/[!-/:-@[-`{-~]/g, '\\$&'),
      } })
      invalidateRepoResources(scope, [{ topic: 'requestList' }])
      setTitle('')
      setSaved({ id: request.id, view })
    } catch (cause) {
      setError(resourceErrorMessage(cause, 'Could not save this idea.'))
    } finally {
      setPending(false)
    }
  }

  return (
    <form onSubmit={event => { void submit(event) }}>
      <div className="flex min-h-12 items-center gap-2 rounded-lg border border-input bg-card py-1.5 pr-2 pl-3 text-muted-foreground focus-within:border-ring focus-within:ring-2 focus-within:ring-accent">
        <Plus aria-hidden className="size-4 shrink-0" />
        <input
          aria-describedby="idea-visibility"
          aria-label="New idea"
          autoComplete="off"
          className="min-w-0 flex-1 bg-transparent text-sm text-foreground outline-none placeholder:text-muted-foreground pointer-coarse:text-base"
          maxLength={256}
          onChange={event => { setTitle(event.target.value); setError(null); setSaved(null) }}
          placeholder={`What should ${params.repo} do next?`}
          readOnly={pending}
          ref={keepTypedBeforeScripts}
          required
          value={title}
        />
        <Button aria-label="Save idea" disabled={pending || !idea} size="icon-sm" title="Save idea" type="submit" variant={idea ? 'default' : 'secondary'}>
          <CornerDownLeft />
        </Button>
      </div>
      <p className={idea ? 'mt-2 text-xs text-muted-foreground' : 'sr-only'} id="idea-visibility">{visibility}</p>
      {error && <p className="mt-2 text-sm text-danger-strong" role="alert">{error}</p>}
      {saved?.view === view && <p className="mt-2 text-sm text-success-strong" role="status">
        Idea saved. <Link className="underline" params={{ ...params, requestId: saved.id }} search={current => ({ view: current.view })} to="/$owner/$repo/requests/$requestId">Open idea</Link>
      </p>}
    </form>
  )
}
