import type { RepoParams } from '@/api/types'
import type { ViewId } from '@/api/types.generated'
import type { ViewFileDependencyResult } from '@/features/repo-detail/repository-file-dependencies-model'

declare global {
  interface Window {
    dependencyLoads: string[]
  }
}

window.dependencyLoads = []

type RepoDependencyFileInput = RepoParams & { path: string }

const file = (path: string) => ({
  blast_radius: { entries: [{ depth: 1, key: 'src/main.ts', node_kind: 'File' as const, via_precision: 'Confirmed' as const }], max_depth: 3, total_visited: 1, truncated: false },
  coverage: 'Analyzed' as const,
  direct_dependencies: [{ coverage: 'Analyzed' as const, edge_kind: 'Import' as const, key: 'src/helper.ts', language: 'TypeScript', node_kind: 'File' as const, precision: 'Confirmed' as const }],
  direct_dependents: [{ coverage: 'Analyzed' as const, edge_kind: 'Import' as const, key: 'src/main.ts', language: 'TypeScript', node_kind: 'File' as const, precision: 'Confirmed' as const }],
  gaps: [],
  language: 'TypeScript',
  path,
})

export async function loadRepositoryViewDependencyFile(
  { data }: { data: RepoDependencyFileInput & { view: ViewId } },
): Promise<ViewFileDependencyResult> {
  window.dependencyLoads.push(`view:${data.view}:${data.path}`)
  const response = { error: null, file: file(data.path), status: 'Ready' as const, view: data.view }
  return { kind: 'map', response, status: response.status }
}

export async function loadRepositoryDependencyFile({ data }: { data: RepoDependencyFileInput }): Promise<never> {
  window.dependencyLoads.push(`full:${data.path}`)
  throw new Error('the full repository map is not part of this fixture')
}

export async function loadRepositoryDependencyReachability(): Promise<never> {
  window.dependencyLoads.push('reachability')
  throw new Error('reachability is not part of this fixture')
}
