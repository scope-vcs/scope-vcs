import { RepoContentError } from '@/components/repo-content-error'
import { RepoHomePage } from '@/features/repo-detail/repo-home-page'
import { useRepoLayout } from '@/features/repo-detail/repo-layout-context'
import { RepositoryCodePending } from '@/features/repo-detail/repository-code-pending'
import { createFileRoute } from '@tanstack/react-router'

export const Route = createFileRoute('/$owner/$repo/_code/')({
  validateSearch: (search: Record<string, unknown>): { preview?: string } => ({
    preview: search.preview === 'home' ? 'home' : undefined,
  }),
  errorComponent: RepoContentError,
  pendingComponent: RepositoryCodePending,
  component: RepoHomeRoute,
})

function RepoHomeRoute() {
  const params = Route.useParams()
  const { repo } = useRepoLayout()
  const { preview } = Route.useSearch()
  return <RepoHomePage preview={preview === 'home'} params={params} repo={repo} />
}
