import type { RequestPresentation, RequestPresentationResponse, RequestStateResponse } from '../../../api/types.generated'

export type VersionedPresentation = RequestPresentation & { version?: number }

export function presentationReply(
  state: RequestStateResponse | null,
  latest: RequestPresentationResponse | null | undefined,
  heldVersion: number | undefined,
): VersionedPresentation | null | undefined {
  if (!state) return null
  if (latest === undefined) return undefined
  if (!latest?.presentation || latest.revision_id !== state.auto_merge.revision_id) return null
  if (latest.revision_id !== null && latest.version === heldVersion) return undefined
  return { ...latest.presentation, version: latest.version }
}
