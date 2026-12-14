import type { RepoParams } from '@/api/types'
import type { RepositoryMemberResponse } from '@/api/types.generated'
import { Link } from '@tanstack/react-router'
import { Globe, LockKeyhole, Users } from 'lucide-react'
import { useRepoLayout, useRepoViews } from './repo-layout-context'
import { ViewLabel } from './repo-member-permissions'
import { viewFiles } from './repo-member-permission-model'
import { settingsAction, SettingsLabel, settingsRow } from './repo-settings-sections'
import type { DependencyClosureSummary } from './repository-dependency-closure-model'
import { viewingAsSearch } from './viewing-as'
import { VisibilityLogSection } from './visibility-log-section'

export function RepositoryViewsSection({
  members,
  params,
  preview,
  summary,
}: {
  members?: RepositoryMemberResponse[]
  params: RepoParams
  preview: boolean
  summary: DependencyClosureSummary | null
}) {
  const { repo } = useRepoLayout()
  const views = useRepoViews()
  return (
    <section className="mt-8 scroll-mt-20 text-sm" id="views">
      <h2 className="mb-3 text-lg font-semibold tracking-tight sm:text-[22px]">Check a view</h2>
      <ul aria-label="Repository views">
        {views.readableBy(repo.access.view).map((view) => {
          const publicView = view.readers === 'anyone'
          const Icon = publicView ? Globe : view.id === views.full ? LockKeyhole : Users
          const readers = members?.filter((member) => views.mayRead(member.permissions.view, view.id))
          const count = summary?.views.find((row) => row.viewId === view.id)?.fileCount
          return (
            <li key={view.id}>
              <Link
                className={settingsRow}
                params={params}
                search={viewingAsSearch(view.id, repo.access.view)}
                title={viewFiles(view, views)}
                to="/$owner/$repo/code"
              >
                <SettingsLabel icon={Icon}><ViewLabel view={view} /></SettingsLabel>
                <span className="text-[13px] text-muted-foreground sm:text-sm">
                  {count === undefined ? viewFiles(view, views) : `${count.toLocaleString()} ${count === 1 ? 'file' : 'files'}`}
                  {' · '}
                  {publicView ? 'Anyone' : readers
                    ? readers.length > 2 ? `@${repo.owner_handle} and ${readers.length} members`
                      : ['@' + repo.owner_handle, ...readers.map((member) => '@' + member.handle)].join(', ')
                    : 'Assigned members'}
                </span>
                <span className={settingsAction}>{preview ? 'Open current' : 'Preview'}</span>
              </Link>
            </li>
          )
        })}
      </ul>
      {views.full && views.mayRead(repo.access.view, views.full) && (
        <VisibilityLogSection params={params} view={views.full} />
      )}
    </section>
  )
}
