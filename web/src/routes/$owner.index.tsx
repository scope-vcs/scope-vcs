import { isNotFoundError } from '@/api/http'
import { loadOwnerProfileForRequest } from '@/api/profile'
import { RouteErrorPage } from '@/components/route-error-page'
import { RouteNotFoundPage } from '@/components/route-not-found-page'
import { OwnerProfilePage } from '@/features/home/owner-profile-page'
import { OwnerProfilePending } from '@/features/home/owner-profile-pending'
import { createFileRoute, notFound } from '@tanstack/react-router'
import { createServerFn } from '@tanstack/react-start'
import { startGitHubImportAuthorization } from './-github-import-actions'

const loadOwnerProfile = createServerFn({ method: 'GET' })
  .validator((input: { owner: string; preview: boolean }) => input)
  .handler(async ({ data }) => {
    try {
      return await loadOwnerProfileForRequest(data.owner, data.preview)
    } catch (error) {
      if (isNotFoundError(error)) notFound({ throw: true })
      throw error
    }
  })

export const Route = createFileRoute('/$owner/')({
  validateSearch: (search): { preview?: 'public' } => search.preview === 'public' ? { preview: 'public' } : {},
  loaderDeps: ({ search }) => ({ preview: search.preview === 'public' }),
  loader: ({ params, deps }) => loadOwnerProfile({ data: { ...params, ...deps } }),
  errorComponent: ({ error }) => (
    <RouteErrorPage
      error={error}
      fallbackMessage="Unexpected profile error"
      title="Profile unavailable"
    />
  ),
  notFoundComponent: RouteNotFoundPage,
  pendingComponent: OwnerProfileRoutePending,
  component: OwnerProfileRoute,
})

function OwnerProfileRoutePending() {
  const { owner } = Route.useParams()
  return <OwnerProfilePending owner={owner} />
}

function OwnerProfileRoute() {
  const { preview } = Route.useSearch()
  return (
    <OwnerProfilePage
      preview={preview === 'public'}
      startImport={startGitHubImportAuthorization}
      state={Route.useLoaderData()}
    />
  )
}
