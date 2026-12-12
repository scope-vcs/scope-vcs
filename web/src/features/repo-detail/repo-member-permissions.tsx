import type { RepositoryMemberPermissions, ViewDefinition } from '@/api/types.generated'
import type { RepoViews } from '@/api/repo-views'
import { useId } from 'react'
import { permissionsForView, pushImpact, viewFiles } from './repo-member-permission-model'

export function ViewLabel({ view }: { view: ViewDefinition }) {
  return (
    <>
      <span className="font-medium">{view.name}</span>
      {view.name.toLowerCase() !== view.id && <code className="ml-1 text-xs text-muted-foreground">{view.id}</code>}
    </>
  )
}

export function MemberAccessSummary({
  permissions,
  views,
}: {
  permissions: RepositoryMemberPermissions
  views?: RepoViews
}) {
  const view = views?.get(permissions.view)
  return (
    <dl className="divide-y divide-border border-y border-border text-sm">
      <div className="grid gap-1 py-3 sm:grid-cols-[9rem_minmax(0,1fr)]">
        <dt className="font-medium">Read access</dt>
        <dd>
          {view && views ? (
            <>
              <ViewLabel view={view} />
              <p className={view.id === views.full ? 'text-warning-strong' : 'text-muted-foreground'}>
                {viewFiles(view, views)}
              </p>
            </>
          ) : <>Files in the <code>{permissions.view}</code> view</>}
        </dd>
      </div>
      <div className="grid gap-1 py-3 sm:grid-cols-[9rem_minmax(0,1fr)]">
        <dt className="font-medium">Changes</dt>
        <dd>{permissions.can_push
          ? pushImpact(permissions.view, views)
          : 'Propose changes for review. Direct pushes are off.'}</dd>
      </div>
      <div className="grid gap-1 py-3 sm:grid-cols-[9rem_minmax(0,1fr)]">
        <dt className="font-medium">File visibility</dt>
        <dd>{permissions.can_change_file_visibility ? 'Can change who can read files.' : 'Cannot change visibility rules.'}</dd>
      </div>
    </dl>
  )
}

export function PermissionEditor({
  disabled,
  onChange,
  permissions,
  views,
}: {
  disabled?: boolean
  onChange: (permissions: RepositoryMemberPermissions) => void
  permissions: RepositoryMemberPermissions | null
  views: RepoViews
}) {
  const group = useId()
  return (
    <fieldset className="min-w-0 text-sm" disabled={disabled}>
      <legend className="mb-2 font-medium">Which view can they read?</legend>
      <div className="divide-y divide-border border-y border-border">
        {views.definitions.map((view) => (
          <label className="flex cursor-pointer items-start gap-3 py-2.5 hover:text-primary" key={view.id}>
            <input
              checked={permissions?.view === view.id}
              className="mt-1 accent-primary"
              name={group}
              onChange={() => onChange(permissionsForView(view.id))}
              required
              type="radio"
              value={view.id}
            />
            <span>
              <ViewLabel view={view} />
              <span className={view.id === views.full ? 'block text-warning-strong' : 'block text-muted-foreground'}>
                {viewFiles(view, views)}
              </span>
            </span>
          </label>
        ))}
      </div>
      {permissions && (
        <div className="mt-4 space-y-3">
          <label className="flex cursor-pointer items-start gap-3">
            <input
              checked={permissions.can_push}
              className="mt-1 accent-primary"
              onChange={(event) => onChange({ ...permissions, can_push: event.target.checked })}
              type="checkbox"
            />
            <span>
              <span className="font-medium">Allow direct pushes</span>
              <span className="block text-muted-foreground">
                {permissions.view === views.full
                  ? 'If enabled, they can push directly to this repository.'
                  : 'If enabled, pushes to main merge automatically without review.'}
              </span>
            </span>
          </label>
          {permissions.view === views.full && (
            <label className="flex cursor-pointer items-start gap-3">
              <input
                checked={permissions.can_change_file_visibility}
                className="mt-1 accent-primary"
                onChange={(event) => onChange({ ...permissions, can_change_file_visibility: event.target.checked })}
                type="checkbox"
              />
              <span>
                <span className="font-medium">Allow changes to file visibility</span>
                <span className="block text-muted-foreground">If enabled, they can change who can read files.</span>
              </span>
            </label>
          )}
        </div>
      )}
    </fieldset>
  )
}
