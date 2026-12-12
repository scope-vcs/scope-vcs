import type { RepoParams } from '@/api/types'
import type { RequestDetailResponse } from '@/api/types.generated'
import { CopyableCodeBlock } from '@/components/copyable-code-block'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from '@/components/ui/dialog'
import { Link } from '@tanstack/react-router'
import { GitBranch } from 'lucide-react'
import { RequestCreateDialog } from '../workspace/request-create-dialog'

export function RequestContribution({ detail, params, scope, viewer }: {
  detail: RequestDetailResponse
  params: RepoParams
  scope: string
  viewer: string
}) {
  const { request, links } = detail
  if (request.state === 'Asked' && !request.permissions.can_attach_change) {
    const draft = links.resolved_by.find((row) => row.author?.id === viewer && row.status === 'Draft')
    return draft ? (
      <Button asChild size="sm">
        <Link params={{ ...params, requestId: draft.id }} to="/$owner/$repo/requests/$requestId">Resume draft</Link>
      </Button>
    ) : (
      <RequestCreateDialog ask={request} kind="draft" params={params} scope={scope} view={request.view} />
    )
  }
  if (!request.permissions.can_push_branch || !request.permissions.can_pull_branch || !request.change) return null
  const change = request.change
  const first = change.pushed_at_unix === null
  const checkout = first
    ? change.base.kind === 'main'
      ? `git switch -c ${change.branch_name} main`
      : `scope request checkout --request ${change.base.request_id}\ngit switch -c ${change.branch_name}`
    : `scope request checkout --request ${request.id}`
  return (
    <Dialog>
      <DialogTrigger asChild>
        <Button size="sm" variant="secondary"><GitBranch /> {first ? 'First push' : 'New revision'}</Button>
      </DialogTrigger>
      <DialogContent className="grid-cols-1">
        <DialogHeader>
          <DialogTitle>{first ? 'Push your first changes' : 'Push a new revision'}</DialogTitle>
          <DialogDescription className="[overflow-wrap:anywhere]">
            In a {request.view} view clone of {params.owner}/{params.repo}, {first
              ? 'create the branch if you haven’t already.'
              : `check out ${change.branch_name} if you haven’t already.`}
          </DialogDescription>
        </DialogHeader>
        <CopyableCodeBlock value={checkout} />
        <p>Commit your changes on that branch, then push them to this request.</p>
        <CopyableCodeBlock value={`scope request push --request ${request.id}`} />
      </DialogContent>
    </Dialog>
  )
}
