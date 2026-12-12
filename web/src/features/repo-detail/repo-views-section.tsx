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
                to="/$owner/$repo/code"
              >
                <Icon className="size-4 shrink-0 text-muted-foreground" />
                <div className="grid min-w-0 flex-1 gap-1 sm:grid-cols-[1fr_1.6fr_1.2fr] sm:items-center sm:gap-4">
                  <div className="min-w-0">
                    <ViewLabel view={view} />
                  </div>
                  <span>{viewFiles(view, views)}</span>
                  <span className="text-[13px] sm:text-right">
                    {publicView ? 'Anyone' : readers
                      ? readers.length > 2 ? `@${repo.owner_handle} and ${readers.length} members`
                        : ['@' + repo.owner_handle, ...readers.map((member) => '@' + member.handle)].join(', ')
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
