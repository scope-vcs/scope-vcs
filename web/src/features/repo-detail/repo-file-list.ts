import type { RepoFileListPayload, RepoFileSummary, RepoListedFile } from '../../api/types'
import { repositoryLandingPath } from './repo-code-route-data'

export function packRepoFiles(files: readonly RepoListedFile[]): RepoFileListPayload['packed_files'] {
  return JSON.stringify(files.map(({ path, label }) => [path, label]))
}

export function unpackRepoFiles(packed: RepoFileListPayload['packed_files']): RepoListedFile[] {
  return (JSON.parse(packed) as Array<[RepoListedFile['path'], RepoListedFile['label']]>)
    .map(([path, label]) => ({ path, label }))
}

export function repoFileSummary(files: ReadonlyArray<Pick<RepoListedFile, 'path'>>): RepoFileSummary {
  return { file_count: files.length, landing_path: repositoryLandingPath(files) }
}
