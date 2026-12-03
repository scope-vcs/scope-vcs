import type { ReadableRepoSummary, RepoLiveState } from '@/api/types'
import { RepoLayoutProvider, useRepoLayout } from '@/features/repo-detail/repo-layout-context'
import {
  RepositoryFileDependenciesPanel,
  RepositoryFileDependenciesToggle,
  useRepositoryFileDependencies,
} from '@/features/repo-detail/repository-file-dependencies-panel'
import { createRoot } from 'react-dom/client'
import '../shared/styles.css'

const live = {
  repo: {
    id: 'dev/public-demo',
    owner_handle: 'dev',
    name: 'public-demo',
    lifecycle_state: 'Ready',
    content_version: 3,
    zones: ['public', 'private'],
    views: [
      { id: 'public', name: 'Public', zones: ['public'], readers: 'anyone' as const },
      { id: 'private', name: 'Private', zones: 'all' as const, readers: 'assigned' as const },
    ],
    access: { actor: 'Public', view: 'public' },
  },
} as RepoLiveState

function SourceDrawer() {
  const repo = useRepoLayout().repo as ReadableRepoSummary
  const dependencies = useRepositoryFileDependencies({
    params: { owner: 'dev', repo: 'public-demo' },
    repo,
    selectedPath: '/src/app.ts',
    version: { kind: 'main' },
  })
  if (!dependencies) return null
  return (
    <main className="mx-auto max-w-4xl px-4">
      <RepositoryFileDependenciesToggle dependencies={dependencies} />
      <RepositoryFileDependenciesPanel dependencies={dependencies} onSelectFilePath={() => {}} />
    </main>
  )
}

createRoot(document.getElementById('root')!).render(
  <RepoLayoutProvider live={live} subscribe={() => () => {}} summaryIdentity="fixture">
    <SourceDrawer />
  </RepoLayoutProvider>,
)
