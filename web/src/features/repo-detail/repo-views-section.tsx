import type { RepoParams } from '@/api/types'
import type { RepositoryMemberResponse } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { Link } from '@tanstack/react-router'
import { ArrowUpRight, Globe, LockKeyhole, UserPlus, Users } from 'lucide-react'
import { useRepoLayout, useRepoViews } from './repo-layout-context'
import { ViewLabel } from './repo-member-permissions'
import { viewFiles } from './repo-member-permission-model'
import { viewingAsSearch } from './viewing-as'

export function RepositoryViewsSection({
  members,
  params,
}: {
  members?: RepositoryMemberResponse[]
  params: RepoParams
}) {
  const { repo } = useRepoLayout()
  const views = useRepoViews()
  const owner = repo.access.actor === 'Owner'
  const ready = repo.lifecycle_state === 'Ready'
  return (
    <section className="scroll-mt-20" id="views">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="page-title">Views and access</h1>
          {owner && !ready && <p className="mt-1 text-sm">Invitations open after the first push.</p>}
        </div>
        {owner && ready && members && (
          <Button asChild>
            <Link params={params} search={{ section: 'invite' }} to="/$owner/$repo/settings">
              <UserPlus /> Invite member
            </Link>
          </Button>
        )}
      </div>
      <ul aria-label="Repository views" className="mt-4 text-sm">
        {views.readableBy(repo.access.view).map((view) => {
          const publicView = view.readers === 'anyone'
          const Icon = publicView ? Globe : view.id === views.full ? LockKeyhole : Users
          const readers = members?.filter((member) => views.mayRead(member.permissions.view, view.id))
          return (
            <li key={view.id}>
              <Link
                className="group -mx-2 grid grid-cols-[auto_minmax(0,1fr)_auto] items-start gap-3 rounded-md px-2 py-3 wrap-anywhere hover:bg-muted/60 focus-visible:bg-muted/60 sm:grid-cols-[auto_calc(var(--settings-label)-1.75rem)_minmax(0,1fr)_minmax(0,0.8fr)_auto] sm:items-center"
                params={params}
                search={viewingAsSearch(view.id, repo.access.view)}
                to="/$owner/$repo/code"
              >
                <Icon className="mt-0.5 size-4 text-muted-foreground sm:mt-0" />
                <div className="grid min-w-0 gap-1 sm:contents">
                  <div className="min-w-0">
                    <ViewLabel view={view} />
                  </div>
                  <span>{viewFiles(view, views)}</span>
                  <span className="text-muted-foreground sm:text-right">
                    {publicView ? 'Anyone' : readers
                      ? readers.length > 2 ? `@${repo.owner_handle} and ${readers.length} members`
                        : ['@' + repo.owner_handle, ...readers.map((member) => '@' + member.handle)].join(', ')
                      : 'Assigned members'}
                  </span>
                </div>
                <ArrowUpRight className="mt-0.5 size-4 text-muted-foreground sm:mt-0 group-hover:text-primary" />
              </Link>
            </li>
          )
        })}
      </ul>
      {owner && repo.vcs_backend === 'git' && (
        <p className="mt-3 text-xs leading-5 text-muted-foreground">
          Edit views with <code>scope view</code> and publish with <code>scope push --main</code>.
        </p>
      )}
    </section>
  )
}
