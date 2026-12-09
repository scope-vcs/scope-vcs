import type { RepositoryRequestDependencyDiffResponse } from '@/api/types.generated'

declare global {
  interface Window {
    dependencyDiffMode: 'edges' | 'crossings' | 'failed'
    dependencyDiffLoads: number
  }
}

window.dependencyDiffMode = 'edges'
window.dependencyDiffLoads = 0

const baseDiff = {
  added_edge_count: 4,
  added_edges: [],
  base_commit_oid: 'a'.repeat(40),
  head_commit_oid: 'b'.repeat(40),
  new_crossing_count: 0,
  new_crossings: [],
  newly_unreferenced_files: [],
  removed_edge_count: 1,
  removed_edges: [],
  resolved_crossing_count: 0,
  resolved_crossings: [],
}

export async function loadRepositoryRequestDependencies(): Promise<RepositoryRequestDependencyDiffResponse> {
  window.dependencyDiffLoads += 1
  if (window.dependencyDiffMode === 'failed') {
    return { diff: null, error: 'Dependency changes unavailable', status: 'Failed' }
  }
  if (window.dependencyDiffMode === 'crossings') {
    return {
      diff: {
        ...baseDiff,
        new_crossing_count: 1,
        new_crossings: [{
          exposed_views: ['public'],
          severity: 'Anyone',
          source_label: 'public',
          source_path: 'web/src/app.ts',
          target_label: 'private',
          target_path: 'core/secret.ts',
        }],
        newly_unreferenced_files: ['web/src/old.ts'],
        resolved_crossing_count: 1,
        resolved_crossings: [{
          exposed_views: ['public'],
          severity: 'Assigned',
          source_label: 'public',
          source_path: 'web/src/legacy.ts',
          target_label: 'private',
          target_path: 'core/internal.ts',
        }],
      },
      error: null,
      status: 'Ready',
    }
  }
  return { diff: baseDiff, error: null, status: 'Ready' }
}
