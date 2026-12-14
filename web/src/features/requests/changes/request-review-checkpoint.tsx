import type { RequestStateResponse } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { shortOid } from '@/lib/short-oid'
import { useState } from 'react'

export type ReviewRevision = { id: string; head: string; storageKey: string }

export function reviewRevisionFor(state: RequestStateResponse, identity: string, isPublic: boolean): ReviewRevision | null {
  const { request } = state.detail
  const head = request.change?.head_oid
  const revision = state.auto_merge
  return head && state.viewer && !isPublic && request.permissions.can_view_activity &&
    revision.request_id === request.id && revision.head_oid === head && revision.revision_id
    ? { head, id: revision.revision_id, storageKey: `scope.review:${identity}` }
    : null
}

export function readReview(revision: ReviewRevision | null) {
  try {
    return revision ? localStorage.getItem(revision.storageKey) : null
  } catch {
    return null
  }
}

export function ReviewCheckpoint({ revision, onReview }: {
  revision: ReviewRevision
  onReview?: (id: string) => void
}) {
  const [reviewed, setReviewed] = useState(() => readReview(revision))
  const [failed, setFailed] = useState(false)
  function save() {
    try {
      localStorage.setItem(revision.storageKey, revision.id)
    } catch {
      setFailed(true)
      return
    }
    setFailed(false)
    setReviewed(revision.id)
    onReview?.(revision.id)
  }
  return (
    <span className="inline-flex flex-wrap items-center gap-2 text-xs">
      {failed && <span className="text-danger-strong" role="alert">Could not save your review on this device.</span>}
      <Button
        aria-disabled={reviewed === revision.id}
        onClick={reviewed === revision.id ? undefined : save}
        size="sm"
        title="Saved in this browser only"
        type="button"
        variant="secondary"
      >
        {reviewed === revision.id ? 'Reviewed on this device' : `Mark reviewed · ${shortOid(revision.head)}`}
      </Button>
    </span>
  )
}
