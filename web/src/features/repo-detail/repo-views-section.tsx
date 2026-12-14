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
          <h1 className="text-2xl font-semibold tracking-tight sm:text-3xl">Views and access</h1>
          <p className="mt-1 text-sm text-muted-foreground">
            {owner && !ready
              ? 'Invite members after the first Scope push is applied.'
              : 'Open a view to see which files its readers can access.'}
          </p>
        </div>
        {owner && ready && members && (
          <Button asChild>
            <Link params={params} search={{ section: 'invite' }} to="/$owner/$repo/settings">
              <UserPlus /> Invite member
            </Link>
          </Button>
        )}
      </div>
      <ul aria-label="Repository views" className="mt-5 divide-y divide-border border-y border-border text-sm">
        {views.readableBy(repo.access.view).map((view) => {
          const publicView = view.readers === 'anyone'
          const Icon = publicView ? Globe : view.id === views.full ? LockKeyhole : Users
          const readers = members?.filter((member) => views.mayRead(member.permissions.view, view.id))
          return (
            <li key={view.id}>
              <Link
                className="group flex items-center gap-3 py-3 wrap-anywhere hover:bg-muted/60"
                params={params}
                search={viewingAsSearch(view.id, repo.access.view)}
                to="/$owner/$repo"
              >
                <Icon className="size-4 shrink-0 text-muted-foreground" />
                <div className="flex min-w-0 flex-1 flex-col gap-1 sm:flex-row sm:items-center sm:justify-between sm:gap-4">
                  <div className="min-w-0">
                    <ViewLabel view={view} />
                    <p className="text-muted-foreground">{viewFiles(view, views)}</p>
                  </div>
                  <span className="text-[13px] text-muted-foreground sm:max-w-[45%] sm:text-right">
                    {publicView ? 'Anyone' : readers
                      ? ['@' + repo.owner_handle, ...readers.map((member) => '@' + member.handle)].join(', ')
                      : 'Assigned members'}
                  </span>
                </div>
                <ArrowUpRight className="size-4 shrink-0 text-muted-foreground group-hover:text-primary" />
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
