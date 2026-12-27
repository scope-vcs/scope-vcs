import type { GitHubConnectionResponse } from '../../api/types.generated'

const MAIN_PUBLICATION_NOT_ALLOWED =
  'Only a maintainer who reads the full view and can change file visibility can turn this on.'
const MAIN_PUBLICATION_UNCONFIRMED =
  'Review public sharing above before publishing main.'

export function mainPublicationBlock(github: GitHubConnectionResponse) {
  if (github.connection?.main_publication.enabled) return null
  if (!github.can_publish_main) return MAIN_PUBLICATION_NOT_ALLOWED
  return github.connection?.public_confirmed ? null : MAIN_PUBLICATION_UNCONFIRMED
}
